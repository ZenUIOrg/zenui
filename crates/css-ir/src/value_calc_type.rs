//! CSS Values & Units Level 4 量纲代数类型推导引擎（纯 AST，零词法/解析器依赖）。
//!
//! 为 `zenui-css-value-parse`（`round()` 等数学函数参数维度校验）与 `zenui-css-ir` /
//! `zenui-style`（相对颜色通道维度校验）提供唯一权威的维度指数向量代数：精确支持多步乘除
//! 单位抵消（如 `10px * (1 / 2px)`、`(10px * 2deg) / (5deg * 4px)`）、百分比归约提示
//! （`percent_hint`）与动态 `var()` 占位。

use crate::value::{CalcExpr, CalcMathArg, Unit};

/// CSS Values 4 数学表达式的基础量纲类别（排除 `<flex>`/`fr` 与未知单位）。
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseDim {
    /// `<length>`
    Length = 0,
    /// `<angle>`
    Angle = 1,
    /// `<time>`
    Time = 2,
    /// `<frequency>`
    Frequency = 3,
    /// `<resolution>`
    Resolution = 4,
    /// `<percentage>`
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

    /// 将 CSS 数值单位映射到基础量纲类别（`<flex>` 与未知单位返回 `None`）。
    #[must_use]
    pub fn from_unit(unit: &Unit) -> Option<Self> {
        match unit {
            Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad => Some(Self::Angle),
            Unit::S | Unit::Ms => Some(Self::Time),
            Unit::Fr => None,
            Unit::Other(u) => match u.to_ascii_lowercase().as_str() {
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
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DimVec {
    /// `[Length, Angle, Time, Frequency, Resolution, Percent]` 各基础量纲的带符号指数。
    pub exponents: [i16; 6],
    /// 百分比归约目标（只可能是非 `Percent` 的 5 个基础量纲之一）。
    pub percent_hint: Option<BaseDim>,
    /// 表达式子树是否依赖 `<percentage>`（含已归约与未归约，如 `atan2(10%, 5%)`）。
    pub uses_percent: bool,
}

impl DimVec {
    /// 构造无量纲 `<number>` 向量。
    #[must_use]
    pub const fn number() -> Self {
        Self {
            exponents: [0; 6],
            percent_hint: None,
            uses_percent: false,
        }
    }

    /// 构造单一基础量纲的 `+1` 次幂向量。
    #[must_use]
    pub const fn unit(dim: BaseDim) -> Self {
        let mut exponents = [0; 6];
        exponents[dim as usize] = 1;
        Self {
            exponents,
            percent_hint: None,
            uses_percent: matches!(dim, BaseDim::Percent),
        }
    }

    /// 是否为无量纲 `<number>`（全部基础量纲指数均为 0）。
    #[must_use]
    pub const fn is_number(&self) -> bool {
        matches!(self.exponents, [0, 0, 0, 0, 0, 0])
    }

    /// 是否为纯 `<length>`（仅 `Length` 指数为 `+1`）。
    #[must_use]
    pub const fn is_length(&self) -> bool {
        matches!(self.exponents, [1, 0, 0, 0, 0, 0])
    }

    /// 是否为纯 `<percentage>`（仅 `Percent` 指数为 `+1`）。
    #[must_use]
    pub const fn is_percentage(&self) -> bool {
        matches!(self.exponents, [0, 0, 0, 0, 0, 1])
    }

    /// 是否为纯 `<angle>`（仅 `Angle` 指数为 `+1`）。
    #[must_use]
    pub const fn is_angle(&self) -> bool {
        matches!(self.exponents, [0, 1, 0, 0, 0, 0])
    }

    /// 是否为 CSS Values 4 合法最终类型：无量纲 `<number>` 或单一基础量纲的 `+1` 次幂。
    #[must_use]
    pub fn is_valid_final(&self) -> bool {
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

    /// CSS Values 4 节点分类合法性不变量：拒绝 `<time-percentage>`、`<frequency-percentage>`
    /// 与 `<resolution-percentage>`，同时允许中间复合量纲与抵消后的无量纲 `<number>`。
    #[must_use]
    pub const fn is_valid_category(&self) -> bool {
        if self.percent_hint.is_none() {
            return true;
        }
        !matches!(
            self.exponents,
            [0, 0, 1, 0, 0, 0] | [0, 0, 0, 1, 0, 0] | [0, 0, 0, 0, 1, 0]
        )
    }

    /// 数学函数产出无量纲 `<number>` 时清空 `percent_hint`，同时保留子树 `uses_percent`。
    const fn clear_hint_if_number(mut self) -> Self {
        if self.is_number() {
            self.percent_hint = None;
        }
        self
    }

    /// 将未绑定 `percent_hint` 且携带 `%` 的中间复合量纲归约为唯一合法最终量纲；
    /// 已是合法最终量纲时原样返回。
    #[must_use]
    pub fn resolve_to_valid_final(self) -> Option<Self> {
        if self.is_valid_final() {
            return self.is_valid_category().then_some(self);
        }
        if self.percent_hint.is_some() || self.exponents[BaseDim::Percent as usize] == 0 {
            return None;
        }
        let mut unique: Option<Self> = None;
        for dim in BaseDim::NON_PERCENT {
            if let Some(cand) = apply_percent_hint(self, dim)
                && cand.is_valid_final()
                && cand.is_valid_category()
            {
                if unique.is_some() {
                    return None;
                }
                unique = Some(cand);
            }
        }
        unique
    }

    /// 归约并要求结果为无量纲 `<number>`（支持 `20% / 1px` 等唯一可抵消比率，仍拒绝纯 `%`）。
    fn resolve_to_number(self) -> Option<Self> {
        let resolved = self.resolve_to_valid_final()?;
        resolved.is_number().then_some(resolved)
    }
}

/// CSS Values 4 数学表达式的量纲类型结果。
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcDimType {
    /// 含 `var()`，最终量纲延后至 resolve 期展开后确定。
    Dynamic,
    /// 静态推导出的精确量纲指数向量。
    Concrete(DimVec),
}

impl CalcDimType {
    pub(crate) fn resolve_to_valid_final(self) -> Option<Self> {
        match self {
            Self::Dynamic => Some(Self::Dynamic),
            Self::Concrete(v) => v.resolve_to_valid_final().map(Self::Concrete),
        }
    }

    pub(crate) const fn clear_hint_if_number(self) -> Self {
        match self {
            Self::Dynamic => Self::Dynamic,
            Self::Concrete(v) => Self::Concrete(v.clear_hint_if_number()),
        }
    }
}

/// 迭代检测数学表达式子树中是否包含 `var()`，用于放行可展开为多实参的动态数学函数调用。
#[doc(hidden)]
#[must_use]
pub fn expr_contains_var(expr: &CalcExpr) -> bool {
    let mut stack = vec![expr];
    while let Some(cur) = stack.pop() {
        match cur {
            CalcExpr::Var { .. } => return true,
            CalcExpr::Neg(inner) => stack.push(inner),
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => {
                stack.push(b);
                stack.push(a);
            }
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                stack.extend(xs.iter().rev());
            }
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
            | CalcExpr::Dimension { .. }
            | CalcExpr::SizeKeyword => {}
        }
    }
    false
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

fn synthesize_percent_hint(a: DimVec, b: DimVec) -> Option<BaseDim> {
    let pct = BaseDim::Percent as usize;
    if a.exponents[pct] == b.exponents[pct] {
        return None;
    }
    let mut diff_dim = None;
    for dim in BaseDim::NON_PERCENT {
        let idx = dim as usize;
        if a.exponents[idx] != b.exponents[idx] {
            if diff_dim.is_some() {
                return None;
            }
            diff_dim = Some(dim);
        }
    }
    let h = diff_dim?;
    let hi = h as usize;
    (a.exponents[hi].checked_add(a.exponents[pct])?
        == b.exponents[hi].checked_add(b.exponents[pct])?)
    .then_some(h)
}

pub(crate) fn add_types(a: CalcDimType, b: CalcDimType) -> Option<CalcDimType> {
    match (a, b) {
        (CalcDimType::Dynamic, _) | (_, CalcDimType::Dynamic) => Some(CalcDimType::Dynamic),
        (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
            let (mut a, mut b) = align_percent_hints(va, vb)?;
            if a.exponents != b.exponents
                && a.percent_hint.is_none()
                && let Some(h) = synthesize_percent_hint(a, b)
            {
                a = apply_percent_hint(a, h)?;
                b = apply_percent_hint(b, h)?;
            }
            if a.exponents != b.exponents {
                return None;
            }
            let out = DimVec {
                exponents: a.exponents,
                percent_hint: a.percent_hint,
                uses_percent: a.uses_percent || b.uses_percent,
            };
            out.is_valid_category()
                .then_some(CalcDimType::Concrete(out))
        }
    }
}

pub(crate) fn mul_types(a: CalcDimType, b: CalcDimType) -> Option<CalcDimType> {
    match (a, b) {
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
            let out = DimVec {
                exponents,
                percent_hint: a.percent_hint,
                uses_percent: a.uses_percent || b.uses_percent,
            };
            out.is_valid_category()
                .then_some(CalcDimType::Concrete(out))
        }
    }
}

pub(crate) fn div_types(a: CalcDimType, b: CalcDimType) -> Option<CalcDimType> {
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
            let out = DimVec {
                exponents,
                percent_hint: a.percent_hint,
                uses_percent: a.uses_percent || b.uses_percent,
            };
            out.is_valid_category()
                .then_some(CalcDimType::Concrete(out))
        }
    }
}

pub(crate) enum InferOp {
    Add,
    Mul,
    Div,
    CombineFinal(usize),
    RoundSingle,
    Abs,
    Sign,
    Trig,
    InvTrig,
    Atan2,
    Pow,
    Log(usize),
    NumberOnly,
}

enum InferFrame<'a> {
    Eval(&'a CalcExpr),
    Apply(InferOp),
}

pub(crate) fn combine_final_results(items: &[CalcDimType]) -> Option<CalcDimType> {
    let mut iter = items.iter().copied();
    let mut acc = iter.next()?.resolve_to_valid_final()?;
    for item in iter {
        let next = item.resolve_to_valid_final()?;
        acc = add_types(acc, next)?;
    }
    Some(acc.clear_hint_if_number())
}

pub(crate) fn apply_infer_op(op: InferOp, results: &mut Vec<CalcDimType>) -> Option<()> {
    let out = match op {
        InferOp::Add => {
            let b = results.pop()?;
            let a = results.pop()?;
            add_types(a, b)?
        }
        InferOp::Mul => {
            let b = results.pop()?;
            let a = results.pop()?;
            mul_types(a, b)?
        }
        InferOp::Div => {
            let b = results.pop()?;
            let a = results.pop()?;
            div_types(a, b)?
        }
        InferOp::CombineFinal(n) => {
            let start = results.len().checked_sub(n)?;
            let combined = combine_final_results(&results[start..])?;
            results.truncate(start);
            combined
        }
        InferOp::RoundSingle => match results.pop()? {
            CalcDimType::Dynamic => CalcDimType::Dynamic,
            CalcDimType::Concrete(v) => {
                CalcDimType::Concrete(v.resolve_to_number()?.clear_hint_if_number())
            }
        },
        InferOp::Abs => results
            .pop()?
            .resolve_to_valid_final()?
            .clear_hint_if_number(),
        InferOp::Sign => match results.pop()?.resolve_to_valid_final()? {
            CalcDimType::Dynamic => CalcDimType::Dynamic,
            CalcDimType::Concrete(v) => CalcDimType::Concrete(DimVec {
                exponents: [0; 6],
                percent_hint: None,
                uses_percent: v.uses_percent,
            }),
        },
        InferOp::Trig => match results.pop()? {
            CalcDimType::Dynamic => CalcDimType::Dynamic,
            CalcDimType::Concrete(v) => {
                let r = v.resolve_to_valid_final()?;
                (r.is_number() || (r.is_angle() && r.percent_hint.is_none())).then_some(
                    CalcDimType::Concrete(DimVec {
                        exponents: [0; 6],
                        percent_hint: None,
                        uses_percent: r.uses_percent,
                    }),
                )?
            }
        },
        InferOp::InvTrig => match results.pop()? {
            CalcDimType::Dynamic => CalcDimType::Dynamic,
            CalcDimType::Concrete(v) => {
                let r = v.resolve_to_number()?;
                CalcDimType::Concrete(DimVec {
                    exponents: [0, 1, 0, 0, 0, 0],
                    percent_hint: None,
                    uses_percent: r.uses_percent,
                })
            }
        },
        InferOp::Atan2 => {
            let tb = results.pop()?;
            let ta = results.pop()?;
            match (ta, tb) {
                (CalcDimType::Dynamic, _) | (_, CalcDimType::Dynamic) => CalcDimType::Dynamic,
                (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
                    if va.is_valid_final() && vb.is_valid_final() {
                        if va.is_number() && vb.is_number() {
                            align_percent_hints(va, vb)?;
                        } else if va.exponents != vb.exponents || va.percent_hint != vb.percent_hint
                        {
                            return None;
                        }
                    } else {
                        add_types(CalcDimType::Concrete(va), CalcDimType::Concrete(vb))?;
                    }
                    CalcDimType::Concrete(DimVec {
                        exponents: [0, 1, 0, 0, 0, 0],
                        percent_hint: None,
                        uses_percent: va.uses_percent || vb.uses_percent,
                    })
                }
            }
        }
        InferOp::Pow => {
            let tb = results.pop()?;
            let ta = results.pop()?;
            match (ta, tb) {
                (CalcDimType::Dynamic, CalcDimType::Dynamic) => CalcDimType::Dynamic,
                (CalcDimType::Dynamic, CalcDimType::Concrete(v))
                | (CalcDimType::Concrete(v), CalcDimType::Dynamic) => {
                    v.resolve_to_number()?;
                    CalcDimType::Dynamic
                }
                (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
                    let ra = va.resolve_to_number()?;
                    let rb = vb.resolve_to_number()?;
                    let (a_aligned, b_aligned) = align_percent_hints(ra, rb)?;
                    CalcDimType::Concrete(DimVec {
                        exponents: [0; 6],
                        percent_hint: None,
                        uses_percent: a_aligned.uses_percent || b_aligned.uses_percent,
                    })
                }
            }
        }
        InferOp::Log(n) => {
            let start = results.len().checked_sub(n)?;
            let mut any_dynamic = false;
            let mut uses_percent = false;
            for item in &results[start..] {
                match *item {
                    CalcDimType::Dynamic => any_dynamic = true,
                    CalcDimType::Concrete(v) => {
                        uses_percent |= v.resolve_to_number()?.uses_percent;
                    }
                }
            }
            results.truncate(start);
            if any_dynamic {
                CalcDimType::Dynamic
            } else {
                CalcDimType::Concrete(DimVec {
                    exponents: [0; 6],
                    percent_hint: None,
                    uses_percent,
                })
            }
        }
        InferOp::NumberOnly => match results.pop()? {
            CalcDimType::Dynamic => CalcDimType::Dynamic,
            CalcDimType::Concrete(v) => {
                let r = v.resolve_to_number()?;
                CalcDimType::Concrete(DimVec {
                    exponents: [0; 6],
                    percent_hint: None,
                    uses_percent: r.uses_percent,
                })
            }
        },
    };
    results.push(out);
    Some(())
}

fn push_math_fn_frames<'a>(
    name: &str,
    args: &'a [CalcMathArg],
    work: &mut Vec<InferFrame<'a>>,
    results: &mut Vec<CalcDimType>,
) -> Option<()> {
    let exprs: Vec<&'a CalcExpr> = args
        .iter()
        .filter_map(|arg| match arg {
            CalcMathArg::Expr(e) => Some(e),
            CalcMathArg::Keyword(_) => None,
        })
        .collect();

    match name {
        "clamp" => {
            if exprs.len() < 3 && exprs.iter().any(|e| expr_contains_var(e)) {
                results.push(CalcDimType::Dynamic);
                Some(())
            } else {
                None
            }
        }
        "round" => match exprs.as_slice() {
            [a] => {
                work.push(InferFrame::Apply(InferOp::RoundSingle));
                work.push(InferFrame::Eval(a));
                Some(())
            }
            [a, b] => {
                work.push(InferFrame::Apply(InferOp::CombineFinal(2)));
                work.push(InferFrame::Eval(b));
                work.push(InferFrame::Eval(a));
                Some(())
            }
            [CalcExpr::Var { .. }, b, c] => {
                work.push(InferFrame::Apply(InferOp::CombineFinal(2)));
                work.push(InferFrame::Eval(c));
                work.push(InferFrame::Eval(b));
                Some(())
            }
            _ => None,
        },
        "mod" | "rem" => {
            if exprs.len() == 1 && expr_contains_var(exprs[0]) {
                results.push(CalcDimType::Dynamic);
                return Some(());
            }
            if exprs.is_empty() {
                return None;
            }
            work.push(InferFrame::Apply(InferOp::CombineFinal(exprs.len())));
            for e in exprs.into_iter().rev() {
                work.push(InferFrame::Eval(e));
            }
            Some(())
        }
        "hypot" => {
            if exprs.is_empty() {
                return None;
            }
            work.push(InferFrame::Apply(InferOp::CombineFinal(exprs.len())));
            for e in exprs.into_iter().rev() {
                work.push(InferFrame::Eval(e));
            }
            Some(())
        }
        "abs" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            work.push(InferFrame::Apply(InferOp::Abs));
            work.push(InferFrame::Eval(a));
            Some(())
        }
        "sign" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            work.push(InferFrame::Apply(InferOp::Sign));
            work.push(InferFrame::Eval(a));
            Some(())
        }
        "sin" | "cos" | "tan" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            work.push(InferFrame::Apply(InferOp::Trig));
            work.push(InferFrame::Eval(a));
            Some(())
        }
        "asin" | "acos" | "atan" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            work.push(InferFrame::Apply(InferOp::InvTrig));
            work.push(InferFrame::Eval(a));
            Some(())
        }
        "atan2" => {
            if exprs.len() == 1 && expr_contains_var(exprs[0]) {
                results.push(CalcDimType::Dynamic);
                return Some(());
            }
            let [a, b] = exprs.as_slice() else {
                return None;
            };
            work.push(InferFrame::Apply(InferOp::Atan2));
            work.push(InferFrame::Eval(b));
            work.push(InferFrame::Eval(a));
            Some(())
        }
        "pow" => {
            if exprs.len() == 1 && expr_contains_var(exprs[0]) {
                results.push(CalcDimType::Dynamic);
                return Some(());
            }
            let [a, b] = exprs.as_slice() else {
                return None;
            };
            work.push(InferFrame::Apply(InferOp::Pow));
            work.push(InferFrame::Eval(b));
            work.push(InferFrame::Eval(a));
            Some(())
        }
        "log" => {
            if !(1..=2).contains(&exprs.len()) {
                return None;
            }
            work.push(InferFrame::Apply(InferOp::Log(exprs.len())));
            for e in exprs.into_iter().rev() {
                work.push(InferFrame::Eval(e));
            }
            Some(())
        }
        "sqrt" | "exp" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            work.push(InferFrame::Apply(InferOp::NumberOnly));
            work.push(InferFrame::Eval(a));
            Some(())
        }
        _ => None,
    }
}

/// 按 CSS Values 4 量纲代数迭代推导 `CalcExpr` 的维度类型；类型不兼容或含非法单位时返回 `None`。
#[doc(hidden)]
#[must_use]
pub fn infer_calc_dim_type(expr: &CalcExpr) -> Option<CalcDimType> {
    let mut work = vec![InferFrame::Eval(expr)];
    let mut results = Vec::new();
    while let Some(frame) = work.pop() {
        match frame {
            InferFrame::Apply(op) => apply_infer_op(op, &mut results)?,
            InferFrame::Eval(cur) => match cur {
                CalcExpr::Number(_) | CalcExpr::Const(_) => {
                    results.push(CalcDimType::Concrete(DimVec::number()));
                }
                CalcExpr::Percentage(_) => {
                    results.push(CalcDimType::Concrete(DimVec::unit(BaseDim::Percent)));
                }
                CalcExpr::Dimension { unit, .. } => {
                    let dim = BaseDim::from_unit(unit)?;
                    results.push(CalcDimType::Concrete(DimVec::unit(dim)));
                }
                CalcExpr::SizeKeyword => {
                    results.push(CalcDimType::Concrete(DimVec::unit(BaseDim::Length)));
                }
                CalcExpr::Var { .. } => results.push(CalcDimType::Dynamic),
                CalcExpr::Neg(inner) => work.push(InferFrame::Eval(inner)),
                CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) => {
                    work.push(InferFrame::Apply(InferOp::Add));
                    work.push(InferFrame::Eval(b));
                    work.push(InferFrame::Eval(a));
                }
                CalcExpr::Mul(a, b) => {
                    work.push(InferFrame::Apply(InferOp::Mul));
                    work.push(InferFrame::Eval(b));
                    work.push(InferFrame::Eval(a));
                }
                CalcExpr::Div(a, b) => {
                    work.push(InferFrame::Apply(InferOp::Div));
                    work.push(InferFrame::Eval(b));
                    work.push(InferFrame::Eval(a));
                }
                CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                    if xs.is_empty() {
                        return None;
                    }
                    work.push(InferFrame::Apply(InferOp::CombineFinal(xs.len())));
                    for x in xs.iter().rev() {
                        work.push(InferFrame::Eval(x));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    work.push(InferFrame::Apply(InferOp::CombineFinal(3)));
                    work.push(InferFrame::Eval(c));
                    work.push(InferFrame::Eval(b));
                    work.push(InferFrame::Eval(a));
                }
                CalcExpr::MathFn { name, args } => {
                    push_math_fn_frames(name, args, &mut work, &mut results)?;
                }
            },
        }
    }
    results.pop()
}
