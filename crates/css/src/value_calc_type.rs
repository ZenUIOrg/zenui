//! CSS Values & Units Level 4 量纲代数类型推导引擎。
//!
//! 为 `value_calc`（`round()` 等数学函数参数维度校验）与 `value_color`（颜色通道维度校验）
//! 提供唯一权威的维度指数向量代数：精确支持多步乘除单位抵消（如 `10px * (1 / 2px)`、
//! `(10px * 2deg) / (5deg * 4px)`）、百分比归约提示（`percent_hint`）与动态 `var()` 占位。

use crate::value::{CalcExpr, CalcMathArg, Unit};

/// CSS Values 4 数学表达式的基础量纲类别（排除 `<flex>`/`fr` 与未知单位）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BaseDim {
    Length = 0,
    Angle = 1,
    Time = 2,
    Frequency = 3,
    Resolution = 4,
    Percent = 5,
}

impl BaseDim {
    const NON_PERCENT: [Self; 5] = [
        Self::Length,
        Self::Angle,
        Self::Time,
        Self::Frequency,
        Self::Resolution,
    ];

    pub(crate) fn from_unit(unit: &Unit) -> Option<Self> {
        match unit {
            Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad => Some(Self::Angle),
            Unit::S | Unit::Ms => Some(Self::Time),
            Unit::Fr => None,
            Unit::Other(u) => match u.as_str() {
                "cm" | "mm" | "q" | "in" | "pc" | "rex" | "rch" | "rcap" | "ric" | "vmin"
                | "vmax" | "vb" | "vi" | "svi" | "svb" | "svmin" | "svmax" | "lvi" | "lvb"
                | "lvmin" | "lvmax" | "dvi" | "dvb" | "dvmin" | "dvmax" => Some(Self::Length),
                "hz" | "khz" => Some(Self::Frequency),
                "dpi" | "dpcm" | "dppx" | "x" => Some(Self::Resolution),
                _ => None,
            },
            _ => Some(Self::Length),
        }
    }
}

/// 静态推导出的维度指数向量及百分比归约状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DimVec {
    /// `[Length, Angle, Time, Frequency, Resolution, Percent]` 各基础量纲的带符号指数。
    pub(crate) exponents: [i16; 6],
    /// 百分比归约目标（只可能是非 `Percent` 的 5 个基础量纲之一）。
    pub(crate) percent_hint: Option<BaseDim>,
    /// 表达式子树是否依赖 `<percentage>`（含已归约与未归约，如 `atan2(10%, 5%)`）。
    pub(crate) uses_percent: bool,
}

impl DimVec {
    pub(crate) const fn number() -> Self {
        Self {
            exponents: [0; 6],
            percent_hint: None,
            uses_percent: false,
        }
    }

    pub(crate) const fn unit(dim: BaseDim) -> Self {
        let mut exponents = [0; 6];
        exponents[dim as usize] = 1;
        Self {
            exponents,
            percent_hint: None,
            uses_percent: matches!(dim, BaseDim::Percent),
        }
    }

    /// 是否为无量纲 `<number>`（全部基础量纲指数均为 0）。
    pub(crate) const fn is_number(&self) -> bool {
        matches!(self.exponents, [0, 0, 0, 0, 0, 0])
    }

    /// 是否为纯 `<percentage>`（仅 `Percent` 指数为 `+1`）。
    pub(crate) const fn is_percentage(&self) -> bool {
        matches!(self.exponents, [0, 0, 0, 0, 0, 1])
    }

    /// 是否为纯 `<angle>`（仅 `Angle` 指数为 `+1`）。
    pub(crate) const fn is_angle(&self) -> bool {
        matches!(self.exponents, [0, 1, 0, 0, 0, 0])
    }

    /// 是否为 CSS Values 4 合法最终类型：无量纲 `<number>` 或单一基础量纲的 `+1` 次幂。
    pub(crate) fn is_valid_final(&self) -> bool {
        let mut non_zero = 0u8;
        for &exp in &self.exponents {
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

    fn unique_non_percent_dim(&self) -> Option<BaseDim> {
        let mut found = None;
        for dim in BaseDim::NON_PERCENT {
            if self.exponents[dim as usize] != 0 {
                if found.is_some() {
                    return None;
                }
                found = Some(dim);
            }
        }
        found
    }
}

/// CSS Values 4 数学表达式的量纲类型结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CalcDimType {
    /// 含 `var()`，最终量纲延后至 resolve 期展开后确定。
    Dynamic,
    /// 静态推导出的精确量纲指数向量。
    Concrete(DimVec),
}

impl CalcDimType {
    fn is_valid_final(self) -> bool {
        match self {
            Self::Dynamic => true,
            Self::Concrete(v) => v.is_valid_final(),
        }
    }
}

fn apply_percent_hint(mut v: DimVec, hint: BaseDim) -> Option<DimVec> {
    if v.percent_hint.is_some_and(|existing| existing != hint) {
        return None;
    }
    let pct_exp = v.exponents[BaseDim::Percent as usize];
    v.exponents[BaseDim::Percent as usize] = 0;
    v.exponents[hint as usize] = v.exponents[hint as usize].checked_add(pct_exp)?;
    v.percent_hint = Some(hint);
    Some(v)
}

fn align_percent_hints(a: DimVec, b: DimVec) -> Option<(DimVec, DimVec)> {
    match (a.percent_hint, b.percent_hint) {
        (Some(h1), Some(h2)) if h1 == h2 => Some((a, b)),
        (Some(_), Some(_)) => None,
        (Some(h), None) => Some((a, apply_percent_hint(b, h)?)),
        (None, Some(h)) => Some((apply_percent_hint(a, h)?, b)),
        (None, None) => Some((a, b)),
    }
}

fn add_types(a: CalcDimType, b: CalcDimType) -> Option<CalcDimType> {
    match (a, b) {
        (CalcDimType::Dynamic, other) | (other, CalcDimType::Dynamic) => Some(other),
        (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
            let (mut a, mut b) = align_percent_hints(va, vb)?;
            if a.exponents != b.exponents && a.percent_hint.is_none() {
                let pct_idx = BaseDim::Percent as usize;
                let hint = if a.exponents[pct_idx] != 0 && b.exponents[pct_idx] == 0 {
                    b.unique_non_percent_dim()
                } else if b.exponents[pct_idx] != 0 && a.exponents[pct_idx] == 0 {
                    a.unique_non_percent_dim()
                } else {
                    None
                };
                if let Some(h) = hint {
                    a = apply_percent_hint(a, h)?;
                    b = apply_percent_hint(b, h)?;
                }
            }
            if a.exponents != b.exponents {
                return None;
            }
            Some(CalcDimType::Concrete(DimVec {
                exponents: a.exponents,
                percent_hint: a.percent_hint,
                uses_percent: a.uses_percent || b.uses_percent,
            }))
        }
    }
}

fn mul_types(a: CalcDimType, b: CalcDimType) -> Option<CalcDimType> {
    match (a, b) {
        // `var()` 可展开为逆量纲比值（如 `1 / 2px`）抵消另一侧量纲，故保留 `Dynamic`。
        (CalcDimType::Dynamic, _) | (_, CalcDimType::Dynamic) => Some(CalcDimType::Dynamic),
        (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
            let (a, b) = align_percent_hints(va, vb)?;
            let mut exponents = [0i16; 6];
            for (slot, (ea, eb)) in exponents
                .iter_mut()
                .zip(a.exponents.iter().zip(b.exponents.iter()))
            {
                *slot = ea.checked_add(*eb)?;
            }
            Some(CalcDimType::Concrete(DimVec {
                exponents,
                percent_hint: a.percent_hint,
                uses_percent: a.uses_percent || b.uses_percent,
            }))
        }
    }
}

fn div_types(a: CalcDimType, b: CalcDimType) -> Option<CalcDimType> {
    match (a, b) {
        (CalcDimType::Dynamic, _) | (_, CalcDimType::Dynamic) => Some(CalcDimType::Dynamic),
        (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
            let (a, b) = align_percent_hints(va, vb)?;
            let mut exponents = [0i16; 6];
            for (slot, (ea, eb)) in exponents
                .iter_mut()
                .zip(a.exponents.iter().zip(b.exponents.iter()))
            {
                *slot = ea.checked_sub(*eb)?;
            }
            Some(CalcDimType::Concrete(DimVec {
                exponents,
                percent_hint: a.percent_hint,
                uses_percent: a.uses_percent || b.uses_percent,
            }))
        }
    }
}

fn combine_final_args<'a>(mut iter: impl Iterator<Item = &'a CalcExpr>) -> Option<CalcDimType> {
    let first = infer_calc_dim_type(iter.next()?)?;
    if !first.is_valid_final() {
        return None;
    }
    let mut acc = first;
    for item in iter {
        let next = infer_calc_dim_type(item)?;
        if !next.is_valid_final() {
            return None;
        }
        acc = add_types(acc, next)?;
    }
    Some(acc)
}

/// 按 CSS Values 4 量纲代数推导 `CalcExpr` 的维度类型；类型不兼容或含非法单位时返回 `None`。
pub(crate) fn infer_calc_dim_type(expr: &CalcExpr) -> Option<CalcDimType> {
    match expr {
        CalcExpr::Number(_) | CalcExpr::Const(_) => Some(CalcDimType::Concrete(DimVec::number())),
        CalcExpr::Percentage(_) => Some(CalcDimType::Concrete(DimVec::unit(BaseDim::Percent))),
        CalcExpr::Dimension { unit, .. } => {
            BaseDim::from_unit(unit).map(|dim| CalcDimType::Concrete(DimVec::unit(dim)))
        }
        CalcExpr::Var { .. } => Some(CalcDimType::Dynamic),
        CalcExpr::Neg(inner) => infer_calc_dim_type(inner),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) => {
            add_types(infer_calc_dim_type(a)?, infer_calc_dim_type(b)?)
        }
        CalcExpr::Mul(a, b) => mul_types(infer_calc_dim_type(a)?, infer_calc_dim_type(b)?),
        CalcExpr::Div(a, b) => div_types(infer_calc_dim_type(a)?, infer_calc_dim_type(b)?),
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => combine_final_args(xs.iter()),
        CalcExpr::Clamp(a, b, c) => {
            combine_final_args([a.as_ref(), b.as_ref(), c.as_ref()].into_iter())
        }
        CalcExpr::MathFn { name, args } => infer_math_fn_type(name, args),
    }
}

fn infer_math_fn_type(name: &str, args: &[CalcMathArg]) -> Option<CalcDimType> {
    let exprs: Vec<&CalcExpr> = args
        .iter()
        .filter_map(|arg| match arg {
            CalcMathArg::Expr(e) => Some(e),
            CalcMathArg::Keyword(_) => None,
        })
        .collect();

    match name {
        "round" => match exprs.as_slice() {
            // 省略步长参数 `B` 时默认 `B = 1`（无量纲 `<number>`）；单个 `var()` 可展开为双参数或数值，保留 `Dynamic`。
            [a] => match infer_calc_dim_type(a)? {
                CalcDimType::Dynamic => Some(CalcDimType::Dynamic),
                CalcDimType::Concrete(v) if v.is_number() => Some(CalcDimType::Concrete(v)),
                CalcDimType::Concrete(_) => None,
            },
            [a, b] => combine_final_args([*a, *b].into_iter()),
            // 3 参数 `round(var(--strategy), b, c)` 首参为动态舍入策略，结果维度由 `b`/`c` 决定。
            [CalcExpr::Var { .. }, b, c] => combine_final_args([*b, *c].into_iter()),
            _ => None,
        },
        "mod" | "rem" | "hypot" => combine_final_args(exprs.into_iter()),
        "abs" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            let ta = infer_calc_dim_type(a)?;
            ta.is_valid_final().then_some(ta)
        }
        "sign" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            let ta = infer_calc_dim_type(a)?;
            if !ta.is_valid_final() {
                return None;
            }
            Some(match ta {
                CalcDimType::Dynamic => CalcDimType::Dynamic,
                CalcDimType::Concrete(v) => CalcDimType::Concrete(DimVec {
                    exponents: [0; 6],
                    percent_hint: v.percent_hint,
                    uses_percent: v.uses_percent,
                }),
            })
        }
        "sin" | "cos" | "tan" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            match infer_calc_dim_type(a)? {
                CalcDimType::Dynamic => Some(CalcDimType::Concrete(DimVec::number())),
                CalcDimType::Concrete(v)
                    if (v.is_number() || v.is_angle()) && v.percent_hint.is_none() =>
                {
                    Some(CalcDimType::Concrete(DimVec {
                        exponents: [0; 6],
                        percent_hint: None,
                        uses_percent: v.uses_percent,
                    }))
                }
                CalcDimType::Concrete(_) => None,
            }
        }
        "asin" | "acos" | "atan" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            match infer_calc_dim_type(a)? {
                CalcDimType::Dynamic => Some(CalcDimType::Concrete(DimVec::unit(BaseDim::Angle))),
                CalcDimType::Concrete(v) if v.is_number() => {
                    let mut out = DimVec::unit(BaseDim::Angle);
                    out.percent_hint = v.percent_hint;
                    out.uses_percent = v.uses_percent;
                    Some(CalcDimType::Concrete(out))
                }
                CalcDimType::Concrete(_) => None,
            }
        }
        "atan2" => {
            let [a, b] = exprs.as_slice() else {
                return None;
            };
            let ta = infer_calc_dim_type(a)?;
            let tb = infer_calc_dim_type(b)?;
            if !ta.is_valid_final() || !tb.is_valid_final() {
                return None;
            }
            let mut out = DimVec::unit(BaseDim::Angle);
            match (ta, tb) {
                (CalcDimType::Dynamic, CalcDimType::Dynamic) => {}
                (CalcDimType::Dynamic, CalcDimType::Concrete(v))
                | (CalcDimType::Concrete(v), CalcDimType::Dynamic) => {
                    out.percent_hint = v.percent_hint;
                    out.uses_percent = v.uses_percent;
                }
                (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
                    // `atan2(10px, 5%)` 在 Chrome 158 中非法，不跨参数合成百分比归约提示。
                    let (a_aligned, b_aligned) = align_percent_hints(va, vb)?;
                    if a_aligned.exponents != b_aligned.exponents {
                        return None;
                    }
                    out.percent_hint = a_aligned.percent_hint;
                    out.uses_percent = a_aligned.uses_percent || b_aligned.uses_percent;
                }
            }
            Some(CalcDimType::Concrete(out))
        }
        "pow" | "sqrt" | "log" | "exp" => {
            let mut hint = None;
            let mut uses_percent = false;
            for &arg in &exprs {
                match infer_calc_dim_type(arg)? {
                    CalcDimType::Dynamic => {}
                    CalcDimType::Concrete(v) if v.is_number() => {
                        if let Some(vh) = v.percent_hint {
                            if hint.is_some_and(|existing| existing != vh) {
                                return None;
                            }
                            hint = Some(vh);
                        }
                        uses_percent |= v.uses_percent;
                    }
                    CalcDimType::Concrete(_) => return None,
                }
            }
            Some(CalcDimType::Concrete(DimVec {
                exponents: [0; 6],
                percent_hint: hint,
                uses_percent,
            }))
        }
        _ => None,
    }
}
