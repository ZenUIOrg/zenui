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

    /// CSS Values 4 节点分类合法性不变量：`calc` 节点结果类别不包含 `<time-percentage>`、
    /// `<frequency-percentage>` 或 `<resolution-percentage>`，任何算术节点归约到单一
    /// `Time`/`Frequency`/`Resolution` 的 `+1` 次幂且携带 `percent_hint` 时（如 `10s + 5%`、
    /// `10s * ((10px + 20%) / 1px)`）非法；中间复合量纲（如 `10s * 2px + 5% * 3px`）与已抵消为
    /// 无量纲 `<number>`（如 `10s / 1% + 5`）合法。
    pub(crate) const fn is_valid_category(&self) -> bool {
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

    /// 将未绑定 `percent_hint` 且携带 `%` 的中间复合量纲（如 `20% / 1px`、`20% * 20% / 1px`）
    /// 归约为唯一合法最终量纲；已是合法最终量纲时原样返回（不提前为纯 `%` 绑定提示）。
    fn resolve_to_valid_final(self) -> Option<Self> {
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CalcDimType {
    /// 含 `var()`，最终量纲延后至 resolve 期展开后确定。
    Dynamic,
    /// 静态推导出的精确量纲指数向量。
    Concrete(DimVec),
}

impl CalcDimType {
    fn resolve_to_valid_final(self) -> Option<Self> {
        match self {
            Self::Dynamic => Some(Self::Dynamic),
            Self::Concrete(v) => v.resolve_to_valid_final().map(Self::Concrete),
        }
    }

    const fn clear_hint_if_number(self) -> Self {
        match self {
            Self::Dynamic => Self::Dynamic,
            Self::Concrete(v) => Self::Concrete(v.clear_hint_if_number()),
        }
    }
}

/// 递归检测数学表达式子树中是否包含 `var()`，用于放行可展开为多实参的动态数学函数调用。
pub(crate) fn expr_contains_var(expr: &CalcExpr) -> bool {
    match expr {
        CalcExpr::Var { .. } => true,
        CalcExpr::Neg(inner) => expr_contains_var(inner),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            expr_contains_var(a) || expr_contains_var(b)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => xs.iter().any(expr_contains_var),
        CalcExpr::Clamp(a, b, c) => {
            expr_contains_var(a) || expr_contains_var(b) || expr_contains_var(c)
        }
        CalcExpr::MathFn { args, .. } => args
            .iter()
            .any(|arg| matches!(arg, CalcMathArg::Expr(e) if expr_contains_var(e))),
        CalcExpr::Number(_)
        | CalcExpr::Const(_)
        | CalcExpr::Percentage(_)
        | CalcExpr::Dimension { .. } => false,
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

/// 按 CSS Values 4 加法量纲归约充要条件推导唯一百分比提示维度：
/// 两侧 `%` 指数不同、仅单一非 `%` 基础量纲指数不同，且该量纲与 `%` 指数之和在两侧相等。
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

fn add_types(a: CalcDimType, b: CalcDimType) -> Option<CalcDimType> {
    match (a, b) {
        // 含 `var()` 的加减子表达式在变量展开前可能引入逗号或其它量纲，单调向上保留 `Dynamic`。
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

fn combine_final_args<'a>(mut iter: impl Iterator<Item = &'a CalcExpr>) -> Option<CalcDimType> {
    let mut acc = infer_calc_dim_type(iter.next()?)?.resolve_to_valid_final()?;
    for item in iter {
        let next = infer_calc_dim_type(item)?.resolve_to_valid_final()?;
        acc = add_types(acc, next)?;
    }
    Some(acc.clear_hint_if_number())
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
        "clamp" => (exprs.len() < 3 && exprs.iter().any(|e| expr_contains_var(e)))
            .then_some(CalcDimType::Dynamic),
        "round" => match exprs.as_slice() {
            // 省略步长参数 `B` 时默认 `B = 1`（无量纲 `<number>`）；含 `var()` 的单参可能展开为多参数或数值，保留 `Dynamic`。
            [a] => match infer_calc_dim_type(a)? {
                CalcDimType::Dynamic => Some(CalcDimType::Dynamic),
                CalcDimType::Concrete(v) => Some(CalcDimType::Concrete(
                    v.resolve_to_number()?.clear_hint_if_number(),
                )),
            },
            [a, b] => combine_final_args([*a, *b].into_iter()),
            // 3 参数 `round(var(--strategy), b, c)` 首参为动态舍入策略，结果维度由 `b`/`c` 决定。
            [CalcExpr::Var { .. }, b, c] => combine_final_args([*b, *c].into_iter()),
            _ => None,
        },
        "mod" | "rem" => {
            if exprs.len() == 1 && expr_contains_var(exprs[0]) {
                return Some(CalcDimType::Dynamic);
            }
            combine_final_args(exprs.into_iter())
        }
        "hypot" => combine_final_args(exprs.into_iter()),
        "abs" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            let ta = infer_calc_dim_type(a)?.resolve_to_valid_final()?;
            Some(ta.clear_hint_if_number())
        }
        "sign" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            let ta = infer_calc_dim_type(a)?.resolve_to_valid_final()?;
            Some(match ta {
                CalcDimType::Dynamic => CalcDimType::Dynamic,
                CalcDimType::Concrete(v) => CalcDimType::Concrete(DimVec {
                    exponents: [0; 6],
                    percent_hint: None,
                    uses_percent: v.uses_percent,
                }),
            })
        }
        "sin" | "cos" | "tan" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            match infer_calc_dim_type(a)? {
                CalcDimType::Dynamic => Some(CalcDimType::Dynamic),
                CalcDimType::Concrete(v) => {
                    let r = v.resolve_to_valid_final()?;
                    (r.is_number() || (r.is_angle() && r.percent_hint.is_none())).then_some(
                        CalcDimType::Concrete(DimVec {
                            exponents: [0; 6],
                            percent_hint: None,
                            uses_percent: r.uses_percent,
                        }),
                    )
                }
            }
        }
        "asin" | "acos" | "atan" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            match infer_calc_dim_type(a)? {
                CalcDimType::Dynamic => Some(CalcDimType::Dynamic),
                CalcDimType::Concrete(v) => {
                    let r = v.resolve_to_number()?;
                    Some(CalcDimType::Concrete(DimVec {
                        exponents: [0, 1, 0, 0, 0, 0],
                        percent_hint: None,
                        uses_percent: r.uses_percent,
                    }))
                }
            }
        }
        "atan2" => {
            if exprs.len() == 1 && expr_contains_var(exprs[0]) {
                return Some(CalcDimType::Dynamic);
            }
            let [a, b] = exprs.as_slice() else {
                return None;
            };
            let ta = infer_calc_dim_type(a)?;
            let tb = infer_calc_dim_type(b)?;
            match (ta, tb) {
                (CalcDimType::Dynamic, _) | (_, CalcDimType::Dynamic) => Some(CalcDimType::Dynamic),
                (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
                    if va.is_valid_final() && vb.is_valid_final() {
                        if va.is_number() && vb.is_number() {
                            // CSS Values 4 要求 `atan2(Y, X)` 两侧量纲具有一致类型（与 `pow` 和
                            // 复合量纲分支对齐）：拒绝冲突的 `percent_hint`（如 `Length` vs `Angle`），
                            // 放行单侧或同源 `percent_hint`（如 `atan2((10px + 20%) / 1px, 2)`）。
                            align_percent_hints(va, vb)?;
                        } else if va.exponents != vb.exponents || va.percent_hint != vb.percent_hint
                        {
                            // 两个最终非纯数维度按精确分类匹配：禁止跨参数合成提示（如 `atan2(10px, 5%)`、
                            // `atan2(10px + 5%, 5px)`）；`Time`/`Frequency`/`Resolution` + `%` 已在
                            // `DimVec::is_valid_category` 处被拒绝。
                            return None;
                        }
                    } else {
                        // `atan2(Y, X)` 允许任意可约同构的中间复合量纲（如 `10px * 2px`、`1 / 2px`）。
                        add_types(CalcDimType::Concrete(va), CalcDimType::Concrete(vb))?;
                    }
                    Some(CalcDimType::Concrete(DimVec {
                        exponents: [0, 1, 0, 0, 0, 0],
                        percent_hint: None,
                        uses_percent: va.uses_percent || vb.uses_percent,
                    }))
                }
            }
        }
        "pow" => {
            if exprs.len() == 1 && expr_contains_var(exprs[0]) {
                return Some(CalcDimType::Dynamic);
            }
            let [a, b] = exprs.as_slice() else {
                return None;
            };
            let ta = infer_calc_dim_type(a)?;
            let tb = infer_calc_dim_type(b)?;
            match (ta, tb) {
                (CalcDimType::Dynamic, CalcDimType::Dynamic) => Some(CalcDimType::Dynamic),
                (CalcDimType::Dynamic, CalcDimType::Concrete(v))
                | (CalcDimType::Concrete(v), CalcDimType::Dynamic) => {
                    v.resolve_to_number().map(|_| CalcDimType::Dynamic)
                }
                (CalcDimType::Concrete(va), CalcDimType::Concrete(vb)) => {
                    let ra = va.resolve_to_number()?;
                    let rb = vb.resolve_to_number()?;
                    let (a_aligned, b_aligned) = align_percent_hints(ra, rb)?;
                    Some(CalcDimType::Concrete(DimVec {
                        exponents: [0; 6],
                        percent_hint: None,
                        uses_percent: a_aligned.uses_percent || b_aligned.uses_percent,
                    }))
                }
            }
        }
        "log" => {
            if !(1..=2).contains(&exprs.len()) {
                return None;
            }
            let mut any_dynamic = false;
            let mut uses_percent = false;
            for &arg in &exprs {
                match infer_calc_dim_type(arg)? {
                    CalcDimType::Dynamic => any_dynamic = true,
                    CalcDimType::Concrete(v) => {
                        uses_percent |= v.resolve_to_number()?.uses_percent;
                    }
                }
            }
            Some(if any_dynamic {
                CalcDimType::Dynamic
            } else {
                CalcDimType::Concrete(DimVec {
                    exponents: [0; 6],
                    percent_hint: None,
                    uses_percent,
                })
            })
        }
        // CSS Values 4 要求 `sqrt()` / `exp()` 入参严格为无量纲 `<number>`；
        // 部分浏览器解析器错误放行 `<percentage>` 或 `<length-percentage>`，此处严格遵循规范拒绝。
        "sqrt" | "exp" => {
            let [a] = exprs.as_slice() else {
                return None;
            };
            match infer_calc_dim_type(a)? {
                CalcDimType::Dynamic => Some(CalcDimType::Dynamic),
                CalcDimType::Concrete(v) => {
                    let r = v.resolve_to_number()?;
                    Some(CalcDimType::Concrete(DimVec {
                        exponents: [0; 6],
                        percent_hint: None,
                        uses_percent: r.uses_percent,
                    }))
                }
            }
        }
        _ => None,
    }
}
