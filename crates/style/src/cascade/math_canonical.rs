//! CSS Values 4/5 数学表达式规范化规约与序列化引擎（供 `calc()` 延迟树与 `calc-size()` 共用）。
//!
//! 将任意有界 `DeferredMathNode` 或 `CalcExpr` 规约为平坦 n 元规范求和/乘积树 `CanonMathNode`：
//! - 保留 IEEE-754 位精确标量（[`MathF64`]），保证语义等价表达式产出完全相同的规范键与 CSS 文本；
//! - 求和按 `%` → `px` → 其余保序合并，自动展开嵌套求和并分配减法符号，不向非有限项添加多余括号；
//! - 乘积将无单位标量置最左、消除 `* 1`、保留 `0 * x`、并将单位字面量移至函数/`size` 之前；
//! - `round()` 自动省略默认策略 `nearest` 与默认无单位步长 `1`。

use super::calc_eval::{format_calc_number, format_css_number};
use super::deferred_math::{DeferredMathNode, MAX_MATH_LENGTH_NODES, MathF64};
use super::types::RoundStrategy;

/// 规范化规约允许的最大递归深度（与 `MAX_CALC_EVAL_DEPTH` 一致，覆盖 64 运算符平坦左结合树）。
pub(crate) const MAX_CANON_MATH_DEPTH: usize = 128;

/// 规范化数学表达式 AST（确定性 `Eq + Hash`，直接支持 `MathLengthId` 与 `ComputedStyle::Eq` 规范去重）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CanonMathNode {
    Num(MathF64),
    Px(MathF64),
    Pct(MathF64),
    UnitVal(MathF64, &'static str),
    Size,
    /// 平坦规范求和：`terms.len() >= 2`，每项为 `(negated, node)`。
    Sum(Vec<(bool, Self)>),
    /// 平坦规范乘积：若 `has_scalar` 为真，`scalar` 置于最左。
    Prod {
        scalar: MathF64,
        has_scalar: bool,
        factors: Vec<Self>,
    },
    Div(Box<Self>, Box<Self>),
    FnCall {
        name: String,
        keyword: Option<String>,
        args: Vec<Self>,
    },
}

impl CanonMathNode {
    pub(crate) fn num(v: f64) -> Self {
        Self::Num(MathF64::from_f64(v))
    }

    pub(crate) fn px(v: f64) -> Self {
        Self::Px(MathF64::from_f64(v))
    }

    pub(crate) fn pct(v: f64) -> Self {
        Self::Pct(MathF64::from_f64(v))
    }

    pub(crate) fn unit_val(v: f64, unit: &'static str) -> Self {
        Self::UnitVal(MathF64::from_f64(v), unit)
    }

    pub(crate) fn negate(self) -> Self {
        match self {
            Self::Num(n) => Self::num(-n.to_f64()),
            Self::Px(v) => Self::px(-v.to_f64()),
            Self::Pct(v) => Self::pct(-v.to_f64()),
            Self::UnitVal(v, u) => Self::unit_val(-v.to_f64(), u),
            Self::Sum(terms) => Self::sum(terms.into_iter().map(|(neg, t)| (!neg, t)).collect()),
            Self::Prod {
                scalar,
                has_scalar,
                factors,
            } => {
                if has_scalar {
                    Self::Prod {
                        scalar: MathF64::from_f64(-scalar.to_f64()),
                        has_scalar: true,
                        factors,
                    }
                } else {
                    Self::prod(
                        Self::num(-1.0),
                        Self::Prod {
                            scalar,
                            has_scalar,
                            factors,
                        },
                    )
                }
            }
            other => Self::Prod {
                scalar: MathF64::from_f64(-1.0),
                has_scalar: true,
                factors: vec![other],
            },
        }
    }

    pub(crate) fn sum(raw_terms: Vec<(bool, Self)>) -> Self {
        let mut pct_sum: Option<f64> = None;
        let mut px_sum: Option<f64> = None;
        let mut others: Vec<(bool, Self)> = Vec::new();
        for (neg, node) in raw_terms {
            push_sum_term(&mut pct_sum, &mut px_sum, &mut others, neg, node);
        }
        let mut out = Vec::with_capacity(
            usize::from(pct_sum.is_some()) + usize::from(px_sum.is_some()) + others.len(),
        );
        if let Some(p) = pct_sum {
            out.push((false, Self::pct(p)));
        }
        if let Some(px) = px_sum {
            out.push((false, Self::px(px)));
        }
        out.extend(others);
        if out.len() == 1 {
            let (neg, single) = out.pop().expect("len checked");
            return if neg { single.negate() } else { single };
        }
        Self::Sum(out)
    }

    pub(crate) fn prod(a: Self, b: Self) -> Self {
        let mut scalar = 1.0;
        let mut has_scalar = false;
        let mut factors = Vec::new();
        push_prod_factor(&mut scalar, &mut has_scalar, &mut factors, a);
        push_prod_factor(&mut scalar, &mut has_scalar, &mut factors, b);
        if factors.is_empty() {
            return Self::num(scalar);
        }
        if has_scalar
            && let Some(idx) = factors
                .iter()
                .position(|f| matches!(f, Self::Px(_) | Self::Pct(_) | Self::UnitVal(_, _)))
        {
            match &mut factors[idx] {
                Self::Px(v) | Self::Pct(v) | Self::UnitVal(v, _) => {
                    *v = MathF64::from_f64(v.to_f64() * scalar);
                }
                _ => {}
            }
            has_scalar = false;
            scalar = 1.0;
        }
        factors.sort_by_key(factor_sort_rank);
        if factors.len() == 1 && (!has_scalar || (scalar == 1.0 && !scalar.is_sign_negative())) {
            return factors.pop().expect("len checked");
        }
        Self::Prod {
            scalar: MathF64::from_f64(scalar),
            has_scalar,
            factors,
        }
    }

    pub(crate) fn div(lhs: Self, rhs: Self) -> Self {
        match rhs {
            Self::Num(d) => Self::prod(lhs, Self::num(1.0 / d.to_f64())),
            other => Self::Div(Box::new(lhs), Box::new(other)),
        }
    }

    /// 构造规范化 `round(...)`：省略默认 `nearest` 策略及默认无单位步长 `1`。
    pub(crate) fn round(keyword: Option<String>, val: Self, step: Option<Self>) -> Self {
        let keyword = keyword.filter(|k| !k.eq_ignore_ascii_case("nearest"));
        let mut args = vec![val];
        if let Some(s) = step {
            let is_default_one = matches!(
                s,
                Self::Num(n) if n.to_f64() == 1.0 && !n.to_f64().is_sign_negative()
            );
            if !is_default_one {
                args.push(s);
            }
        }
        Self::FnCall {
            name: "round".to_owned(),
            keyword,
            args,
        }
    }

    /// 将有界 [`DeferredMathNode`] 转换为规范 [`CanonMathNode`]；超深或超大树返回 `None` 以退回迭代格式化器。
    pub(crate) fn from_deferred(node: &DeferredMathNode) -> Option<Self> {
        if node.node_count_capped(MAX_MATH_LENGTH_NODES) > MAX_MATH_LENGTH_NODES {
            return None;
        }
        from_deferred_depth(node, 0)
    }

    /// 按 CSS Values 4/5 规范格式化为表达式内部文本（不包裹外层 `calc(...)`，供 `calc-size()` 直接使用）。
    pub(crate) fn format_inner(&self) -> String {
        format_node(self, false, false)
    }

    /// 按 CSS Values 4/5 规范格式化为独立 CSS 计算值（单个数学函数或有限字面量不包裹 `calc(...)`）。
    pub(crate) fn format_standalone(&self) -> String {
        match self {
            Self::FnCall { .. } => self.format_inner(),
            Self::Num(v) | Self::Px(v) | Self::Pct(v) | Self::UnitVal(v, _)
                if v.to_f64().is_finite() =>
            {
                self.format_inner()
            }
            _ => format!("calc({})", self.format_inner()),
        }
    }
}

fn push_sum_term(
    pct_sum: &mut Option<f64>,
    px_sum: &mut Option<f64>,
    others: &mut Vec<(bool, CanonMathNode)>,
    negated: bool,
    node: CanonMathNode,
) {
    match node {
        CanonMathNode::Sum(inner) => {
            for (inner_neg, inner_node) in inner {
                push_sum_term(pct_sum, px_sum, others, negated ^ inner_neg, inner_node);
            }
        }
        CanonMathNode::Pct(v) => {
            let signed = if negated { -v.to_f64() } else { v.to_f64() };
            *pct_sum = Some(pct_sum.map_or(signed, |acc| acc + signed));
        }
        CanonMathNode::Px(v) => {
            let signed = if negated { -v.to_f64() } else { v.to_f64() };
            *px_sum = Some(px_sum.map_or(signed, |acc| acc + signed));
        }
        CanonMathNode::Num(v) => {
            let signed = if negated { -v.to_f64() } else { v.to_f64() };
            if let Some((_, CanonMathNode::Num(existing))) = others
                .iter_mut()
                .find(|(n, item)| !*n && matches!(item, CanonMathNode::Num(_)))
            {
                *existing = MathF64::from_f64(existing.to_f64() + signed);
            } else {
                others.push((false, CanonMathNode::num(signed)));
            }
        }
        other => others.push((negated, other)),
    }
}

fn push_prod_factor(
    scalar: &mut f64,
    has_scalar: &mut bool,
    factors: &mut Vec<CanonMathNode>,
    node: CanonMathNode,
) {
    match node {
        CanonMathNode::Num(n) => {
            let v = n.to_f64();
            *scalar = if *has_scalar { *scalar * v } else { v };
            *has_scalar = true;
        }
        CanonMathNode::Prod {
            scalar: s,
            has_scalar: hs,
            factors: inner,
        } => {
            if hs {
                let sv = s.to_f64();
                *scalar = if *has_scalar { *scalar * sv } else { sv };
                *has_scalar = true;
            }
            for f in inner {
                push_prod_factor(scalar, has_scalar, factors, f);
            }
        }
        other => factors.push(other),
    }
}

fn factor_sort_rank(node: &CanonMathNode) -> u8 {
    match node {
        CanonMathNode::Num(_) => 0,
        CanonMathNode::Px(_)
        | CanonMathNode::Pct(_)
        | CanonMathNode::UnitVal(_, _)
        | CanonMathNode::Sum(_)
        | CanonMathNode::Div(_, _) => 1,
        _ => 2,
    }
}

fn from_deferred_depth(node: &DeferredMathNode, depth: usize) -> Option<CanonMathNode> {
    if depth > MAX_CANON_MATH_DEPTH {
        return None;
    }
    let next = depth + 1;
    Some(match node {
        DeferredMathNode::Number(n) => CanonMathNode::Num(*n),
        DeferredMathNode::Px(px) => CanonMathNode::px(px.to_f64_px()),
        DeferredMathNode::PxExact(v) => CanonMathNode::Px(*v),
        DeferredMathNode::Percent(p) => CanonMathNode::pct(p.to_f64_percent()),
        DeferredMathNode::PercentExact(v) => CanonMathNode::Pct(*v),
        DeferredMathNode::Linear { percent, px } => CanonMathNode::sum(vec![
            (false, CanonMathNode::pct(percent.to_f64_percent())),
            (false, CanonMathNode::px(px.to_f64_px())),
        ]),
        DeferredMathNode::Min(items) => CanonMathNode::FnCall {
            name: "min".to_owned(),
            keyword: None,
            args: items
                .iter()
                .map(|x| from_deferred_depth(x, next))
                .collect::<Option<Vec<_>>>()?,
        },
        DeferredMathNode::Max(items) => CanonMathNode::FnCall {
            name: "max".to_owned(),
            keyword: None,
            args: items
                .iter()
                .map(|x| from_deferred_depth(x, next))
                .collect::<Option<Vec<_>>>()?,
        },
        DeferredMathNode::Hypot(items) => CanonMathNode::FnCall {
            name: "hypot".to_owned(),
            keyword: None,
            args: items
                .iter()
                .map(|x| from_deferred_depth(x, next))
                .collect::<Option<Vec<_>>>()?,
        },
        DeferredMathNode::Clamp(lo, pref, hi) => CanonMathNode::FnCall {
            name: "clamp".to_owned(),
            keyword: None,
            args: vec![
                from_deferred_depth(lo, next)?,
                from_deferred_depth(pref, next)?,
                from_deferred_depth(hi, next)?,
            ],
        },
        DeferredMathNode::Add(a, b) => CanonMathNode::sum(vec![
            (false, from_deferred_depth(a, next)?),
            (false, from_deferred_depth(b, next)?),
        ]),
        DeferredMathNode::Sub(a, b) => CanonMathNode::sum(vec![
            (false, from_deferred_depth(a, next)?),
            (true, from_deferred_depth(b, next)?),
        ]),
        DeferredMathNode::Scale(inner, s) => {
            CanonMathNode::prod(from_deferred_depth(inner, next)?, CanonMathNode::Num(*s))
        }
        DeferredMathNode::Mul(a, b) => {
            CanonMathNode::prod(from_deferred_depth(a, next)?, from_deferred_depth(b, next)?)
        }
        DeferredMathNode::Div(a, b) => {
            CanonMathNode::div(from_deferred_depth(a, next)?, from_deferred_depth(b, next)?)
        }
        DeferredMathNode::Abs(inner) => CanonMathNode::FnCall {
            name: "abs".to_owned(),
            keyword: None,
            args: vec![from_deferred_depth(inner, next)?],
        },
        DeferredMathNode::Sign(inner) => CanonMathNode::FnCall {
            name: "sign".to_owned(),
            keyword: None,
            args: vec![from_deferred_depth(inner, next)?],
        },
        DeferredMathNode::Round(strategy, a, b) => {
            let kw = match strategy {
                RoundStrategy::Nearest => None,
                RoundStrategy::Up => Some("up".to_owned()),
                RoundStrategy::Down => Some("down".to_owned()),
                RoundStrategy::ToZero => Some("to-zero".to_owned()),
            };
            CanonMathNode::round(
                kw,
                from_deferred_depth(a, next)?,
                Some(from_deferred_depth(b, next)?),
            )
        }
        DeferredMathNode::Mod(a, b) => CanonMathNode::FnCall {
            name: "mod".to_owned(),
            keyword: None,
            args: vec![from_deferred_depth(a, next)?, from_deferred_depth(b, next)?],
        },
        DeferredMathNode::Rem(a, b) => CanonMathNode::FnCall {
            name: "rem".to_owned(),
            keyword: None,
            args: vec![from_deferred_depth(a, next)?, from_deferred_depth(b, next)?],
        },
        DeferredMathNode::Sin { arg, is_deg } => {
            let inner = from_deferred_depth(arg, next)?;
            let arg_node = if *is_deg {
                CanonMathNode::prod(inner, CanonMathNode::unit_val(1.0, "deg"))
            } else {
                inner
            };
            CanonMathNode::FnCall {
                name: "sin".to_owned(),
                keyword: None,
                args: vec![arg_node],
            }
        }
        DeferredMathNode::Cos { arg, is_deg } => {
            let inner = from_deferred_depth(arg, next)?;
            let arg_node = if *is_deg {
                CanonMathNode::prod(inner, CanonMathNode::unit_val(1.0, "deg"))
            } else {
                inner
            };
            CanonMathNode::FnCall {
                name: "cos".to_owned(),
                keyword: None,
                args: vec![arg_node],
            }
        }
        DeferredMathNode::Tan { arg, is_deg } => {
            let inner = from_deferred_depth(arg, next)?;
            let arg_node = if *is_deg {
                CanonMathNode::prod(inner, CanonMathNode::unit_val(1.0, "deg"))
            } else {
                inner
            };
            CanonMathNode::FnCall {
                name: "tan".to_owned(),
                keyword: None,
                args: vec![arg_node],
            }
        }
        DeferredMathNode::Asin(inner) => CanonMathNode::Div(
            Box::new(CanonMathNode::FnCall {
                name: "asin".to_owned(),
                keyword: None,
                args: vec![from_deferred_depth(inner, next)?],
            }),
            Box::new(CanonMathNode::unit_val(1.0, "deg")),
        ),
        DeferredMathNode::Acos(inner) => CanonMathNode::Div(
            Box::new(CanonMathNode::FnCall {
                name: "acos".to_owned(),
                keyword: None,
                args: vec![from_deferred_depth(inner, next)?],
            }),
            Box::new(CanonMathNode::unit_val(1.0, "deg")),
        ),
        DeferredMathNode::Atan(inner) => CanonMathNode::Div(
            Box::new(CanonMathNode::FnCall {
                name: "atan".to_owned(),
                keyword: None,
                args: vec![from_deferred_depth(inner, next)?],
            }),
            Box::new(CanonMathNode::unit_val(1.0, "deg")),
        ),
        DeferredMathNode::Atan2(y, x) => CanonMathNode::Div(
            Box::new(CanonMathNode::FnCall {
                name: "atan2".to_owned(),
                keyword: None,
                args: vec![from_deferred_depth(y, next)?, from_deferred_depth(x, next)?],
            }),
            Box::new(CanonMathNode::unit_val(1.0, "deg")),
        ),
        DeferredMathNode::Pow(a, b) => CanonMathNode::FnCall {
            name: "pow".to_owned(),
            keyword: None,
            args: vec![from_deferred_depth(a, next)?, from_deferred_depth(b, next)?],
        },
        DeferredMathNode::Sqrt(inner) => CanonMathNode::FnCall {
            name: "sqrt".to_owned(),
            keyword: None,
            args: vec![from_deferred_depth(inner, next)?],
        },
        DeferredMathNode::Exp(inner) => CanonMathNode::FnCall {
            name: "exp".to_owned(),
            keyword: None,
            args: vec![from_deferred_depth(inner, next)?],
        },
        DeferredMathNode::Log(a, opt_b) => {
            let mut args = vec![from_deferred_depth(a, next)?];
            if let Some(b) = opt_b {
                args.push(from_deferred_depth(b, next)?);
            }
            CanonMathNode::FnCall {
                name: "log".to_owned(),
                keyword: None,
                args,
            }
        }
        DeferredMathNode::ClampNonNegative(inner) => from_deferred_depth(inner, next)?,
    })
}

fn needs_parens_in_sum(node: &CanonMathNode) -> bool {
    matches!(node, CanonMathNode::Prod { .. } | CanonMathNode::Div(_, _))
}

fn needs_parens_in_prod(node: &CanonMathNode) -> bool {
    match node {
        CanonMathNode::Sum(_) | CanonMathNode::Prod { .. } | CanonMathNode::Div(_, _) => true,
        CanonMathNode::Px(v) | CanonMathNode::Pct(v) | CanonMathNode::UnitVal(v, _) => {
            !v.to_f64().is_finite()
        }
        _ => false,
    }
}

fn format_unit_val(v: f64, unit: &str) -> String {
    if !v.is_finite() {
        format!("{} * 1{unit}", format_calc_number(v))
    } else {
        format!("{}{unit}", format_css_number(v))
    }
}

fn format_node(node: &CanonMathNode, in_sum: bool, in_prod: bool) -> String {
    let wrap = (in_sum && needs_parens_in_sum(node)) || (in_prod && needs_parens_in_prod(node));
    let inner = match node {
        CanonMathNode::Num(n) => format_calc_number(n.to_f64()),
        CanonMathNode::Px(v) => format_unit_val(v.to_f64(), "px"),
        CanonMathNode::Pct(v) => format_unit_val(v.to_f64(), "%"),
        CanonMathNode::UnitVal(v, u) => format_unit_val(v.to_f64(), u),
        CanonMathNode::Size => "size".to_owned(),
        CanonMathNode::Sum(terms) => {
            let mut out = String::new();
            for (idx, (neg, term)) in terms.iter().enumerate() {
                if idx == 0 {
                    if *neg {
                        out.push_str(&format_node(&term.clone().negate(), true, false));
                    } else {
                        out.push_str(&format_node(term, true, false));
                    }
                    continue;
                }
                if *neg {
                    out.push_str(" - ");
                    out.push_str(&format_node(term, true, false));
                } else {
                    match term {
                        CanonMathNode::Px(v) if v.to_f64() < 0.0 => {
                            out.push_str(" - ");
                            out.push_str(&format_unit_val(-v.to_f64(), "px"));
                        }
                        CanonMathNode::Pct(v) if v.to_f64() < 0.0 => {
                            out.push_str(" - ");
                            out.push_str(&format_unit_val(-v.to_f64(), "%"));
                        }
                        CanonMathNode::Num(v) if v.to_f64() < 0.0 => {
                            out.push_str(" - ");
                            out.push_str(&format_calc_number(-v.to_f64()));
                        }
                        _ => {
                            out.push_str(" + ");
                            out.push_str(&format_node(term, true, false));
                        }
                    }
                }
            }
            out
        }
        CanonMathNode::Prod {
            scalar,
            has_scalar,
            factors,
        } => {
            let sv = scalar.to_f64();
            let mut parts = Vec::with_capacity(factors.len() + usize::from(*has_scalar));
            if *has_scalar && !(sv == 1.0 && !sv.is_sign_negative()) {
                parts.push(format_calc_number(sv));
            }
            for factor in factors {
                parts.push(format_node(factor, false, true));
            }
            parts.join(" * ")
        }
        CanonMathNode::Div(a, b) => format!(
            "{} / {}",
            format_node(a, false, true),
            format_node(b, false, true)
        ),
        CanonMathNode::FnCall {
            name,
            keyword,
            args,
        } => {
            let mut rendered = Vec::with_capacity(args.len() + usize::from(keyword.is_some()));
            if let Some(kw) = keyword {
                rendered.push(kw.clone());
            }
            for arg in args {
                rendered.push(format_node(arg, false, false));
            }
            format!("{name}({})", rendered.join(", "))
        }
    };
    if wrap { format!("({inner})") } else { inner }
}
