//! 延迟求值的混合长度/百分比数学表达式树与有界驻留池。
//!
//! 所有树遍历（`Drop`、`Clone`、`PartialEq`、`Hash`、`Debug`、`evaluate_px`、`to_css_string`
//! 与节点计数）均采用显式堆工作栈迭代实现，彻底消除深层嵌套数学树触发调用栈溢出的可能；
//! 同时在驻留池入池前对单条表达式施加节点数与格式化字节上限，并通过 `Arc` 单副本共享，
//! 避免恶意超长 `min()`/`max()`/`hypot()` 放大全局内存。

use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use super::slab::ChunkedSlab;

use super::types::{FixedPercent, FixedPx, LengthPercentage, MAX_CSS_PX_VALUE, RoundStrategy};

/// 混合长度/百分比数学表达式驻留表容量上限。
pub const MAX_INTERNED_MATH_LENGTHS: usize = 16_384;

/// 单条驻留延迟数学表达式允许的最大 AST 节点数，避免超大 `min()`/`max()` 永久占用全局表。
pub(crate) const MAX_MATH_LENGTH_NODES: usize = 256;

/// 单条驻留延迟数学表达式允许的最大序列化字节数。
pub(crate) const MAX_MATH_LENGTH_CSS_BYTES: usize = 4_096;

/// 规范化后的无单位 IEEE-754 双精度标量位表示（用于延迟数学节点，保留 `-0.0`、`±inf` 与全 53 位尾数精度，同时规范化 `NaN` 满足确定性 `Eq + Hash`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MathF64(u64);

impl MathF64 {
    pub(crate) const ZERO: Self = Self(0);

    pub(crate) fn from_f64(value: f64) -> Self {
        if value.is_nan() {
            Self(f64::NAN.to_bits())
        } else {
            Self(value.to_bits())
        }
    }

    pub(crate) const fn to_f64(self) -> f64 {
        f64::from_bits(self.0)
    }
}

/// 规范化后的混合长度/百分比数学表达式节点（仅含整数与位编码，满足确定性 `Eq + Hash`，全部遍历迭代安全）。
pub(crate) enum DeferredMathNode {
    /// 无单位标量数（供 `sign()` / 混合乘除 / `round()` 步长）。
    Number(MathF64),
    /// 绝对像素。
    Px(FixedPx),
    /// 超出 `FixedPx` 范围或非有限（`NaN`/`±infinity`）的高精度像素节点（避免中间量过早钳制或退化）。
    PxExact(MathF64),
    /// 纯百分比。
    Percent(FixedPercent),
    /// 超出 `FixedPercent` 范围的高精度纯百分比（保留如 `3.40282e+38%` 供计算值序列化与继承）。
    PercentExact(MathF64),
    /// 线性组合 `percent + px`。
    Linear { percent: FixedPercent, px: FixedPx },
    /// `min(a, b, ...)`
    Min(Vec<Self>),
    /// `max(a, b, ...)`
    Max(Vec<Self>),
    /// `clamp(lo, pref, hi)`
    Clamp(Box<Self>, Box<Self>, Box<Self>),
    /// 加法。
    Add(Box<Self>, Box<Self>),
    /// 减法。
    Sub(Box<Self>, Box<Self>),
    /// 按无单位标量缩放。
    Scale(Box<Self>, MathF64),
    /// 动态标量乘法（如 `sign(10% - 50px) * -10px`）。
    Mul(Box<Self>, Box<Self>),
    /// 动态除法（同维比值或除以动态标量）。
    Div(Box<Self>, Box<Self>),
    /// `abs(x)`
    Abs(Box<Self>),
    /// `sign(x)`
    Sign(Box<Self>),
    /// `round(strategy, x, step)`
    Round(RoundStrategy, Box<Self>, Box<Self>),
    /// `mod(a, b)`
    Mod(Box<Self>, Box<Self>),
    /// `rem(a, b)`
    Rem(Box<Self>, Box<Self>),
    /// `hypot(a, b, ...)`
    Hypot(Vec<Self>),
    /// `sin(x)`（`is_deg == true` 时入参为角度制，否则为弧度制）。
    Sin { arg: Box<Self>, is_deg: bool },
    /// `cos(x)`（`is_deg == true` 时入参为角度制，否则为弧度制）。
    Cos { arg: Box<Self>, is_deg: bool },
    /// `tan(x)`（`is_deg == true` 时入参为角度制，否则为弧度制）。
    Tan { arg: Box<Self>, is_deg: bool },
    /// `asin(x)`（输出角度制）。
    Asin(Box<Self>),
    /// `acos(x)`（输出角度制）。
    Acos(Box<Self>),
    /// `atan(x)`（输出角度制）。
    Atan(Box<Self>),
    /// `atan2(y, x)`（输出角度制）。
    Atan2(Box<Self>, Box<Self>),
    /// `pow(a, b)`
    Pow(Box<Self>, Box<Self>),
    /// `sqrt(x)`
    Sqrt(Box<Self>),
    /// `exp(x)`
    Exp(Box<Self>),
    /// `log(a)` 或 `log(a, base)`
    Log(Box<Self>, Option<Box<Self>>),
    /// 非负属性使用值期钳制（求值结果 `max(0px, inner)`，保持原始计算值文本序列化）。
    ClampNonNegative(Box<Self>),
}

fn take_math_children(node: &mut DeferredMathNode, out: &mut Vec<DeferredMathNode>) {
    let take_box = |b: &mut Box<DeferredMathNode>| {
        std::mem::replace(b.as_mut(), DeferredMathNode::Number(MathF64::ZERO))
    };
    match node {
        DeferredMathNode::Number(_)
        | DeferredMathNode::Px(_)
        | DeferredMathNode::PxExact(_)
        | DeferredMathNode::Percent(_)
        | DeferredMathNode::PercentExact(_)
        | DeferredMathNode::Linear { .. } => {}
        DeferredMathNode::Min(v) | DeferredMathNode::Max(v) | DeferredMathNode::Hypot(v) => {
            out.append(v);
        }
        DeferredMathNode::Clamp(a, b, c) => {
            out.push(take_box(a));
            out.push(take_box(b));
            out.push(take_box(c));
        }
        DeferredMathNode::Add(a, b)
        | DeferredMathNode::Sub(a, b)
        | DeferredMathNode::Mul(a, b)
        | DeferredMathNode::Div(a, b)
        | DeferredMathNode::Round(_, a, b)
        | DeferredMathNode::Mod(a, b)
        | DeferredMathNode::Rem(a, b)
        | DeferredMathNode::Atan2(a, b)
        | DeferredMathNode::Pow(a, b) => {
            out.push(take_box(a));
            out.push(take_box(b));
        }
        DeferredMathNode::Scale(a, _)
        | DeferredMathNode::Abs(a)
        | DeferredMathNode::Sign(a)
        | DeferredMathNode::Sin { arg: a, .. }
        | DeferredMathNode::Cos { arg: a, .. }
        | DeferredMathNode::Tan { arg: a, .. }
        | DeferredMathNode::Asin(a)
        | DeferredMathNode::Acos(a)
        | DeferredMathNode::Atan(a)
        | DeferredMathNode::Sqrt(a)
        | DeferredMathNode::Exp(a)
        | DeferredMathNode::ClampNonNegative(a) => {
            out.push(take_box(a));
        }
        DeferredMathNode::Log(a, opt_b) => {
            out.push(take_box(a));
            if let Some(mut b) = opt_b.take() {
                out.push(take_box(&mut b));
            }
        }
    }
}

impl Drop for DeferredMathNode {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        take_math_children(self, &mut stack);
        while let Some(mut node) = stack.pop() {
            take_math_children(&mut node, &mut stack);
        }
    }
}

enum CloneOp {
    Min(usize),
    Max(usize),
    Hypot(usize),
    Clamp,
    Add,
    Sub,
    Scale(MathF64),
    Mul,
    Div,
    Abs,
    Sign,
    Round(RoundStrategy),
    Mod,
    Rem,
    Sin(bool),
    Cos(bool),
    Tan(bool),
    Asin,
    Acos,
    Atan,
    Atan2,
    Pow,
    Sqrt,
    Exp,
    Log(bool),
    ClampNonNegative,
}

enum CloneTask<'a> {
    Visit(&'a DeferredMathNode),
    Build(CloneOp),
}

impl Clone for DeferredMathNode {
    fn clone(&self) -> Self {
        let mut tasks = vec![CloneTask::Visit(self)];
        let mut vals: Vec<Self> = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                CloneTask::Visit(node) => match node {
                    Self::Number(n) => vals.push(Self::Number(*n)),
                    Self::Px(p) => vals.push(Self::Px(*p)),
                    Self::PxExact(p) => vals.push(Self::PxExact(*p)),
                    Self::Percent(p) => vals.push(Self::Percent(*p)),
                    Self::PercentExact(p) => vals.push(Self::PercentExact(*p)),
                    Self::Linear { percent, px } => vals.push(Self::Linear {
                        percent: *percent,
                        px: *px,
                    }),
                    Self::Min(items) => {
                        tasks.push(CloneTask::Build(CloneOp::Min(items.len())));
                        for item in items.iter().rev() {
                            tasks.push(CloneTask::Visit(item));
                        }
                    }
                    Self::Max(items) => {
                        tasks.push(CloneTask::Build(CloneOp::Max(items.len())));
                        for item in items.iter().rev() {
                            tasks.push(CloneTask::Visit(item));
                        }
                    }
                    Self::Hypot(items) => {
                        tasks.push(CloneTask::Build(CloneOp::Hypot(items.len())));
                        for item in items.iter().rev() {
                            tasks.push(CloneTask::Visit(item));
                        }
                    }
                    Self::Clamp(a, b, c) => {
                        tasks.push(CloneTask::Build(CloneOp::Clamp));
                        tasks.push(CloneTask::Visit(c));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Add(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Add));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Sub(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Sub));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Scale(a, s) => {
                        tasks.push(CloneTask::Build(CloneOp::Scale(*s)));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Mul(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Mul));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Div(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Div));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Abs(a) => {
                        tasks.push(CloneTask::Build(CloneOp::Abs));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Sign(a) => {
                        tasks.push(CloneTask::Build(CloneOp::Sign));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Round(s, a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Round(*s)));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Mod(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Mod));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Rem(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Rem));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Sin { arg, is_deg } => {
                        tasks.push(CloneTask::Build(CloneOp::Sin(*is_deg)));
                        tasks.push(CloneTask::Visit(arg));
                    }
                    Self::Cos { arg, is_deg } => {
                        tasks.push(CloneTask::Build(CloneOp::Cos(*is_deg)));
                        tasks.push(CloneTask::Visit(arg));
                    }
                    Self::Tan { arg, is_deg } => {
                        tasks.push(CloneTask::Build(CloneOp::Tan(*is_deg)));
                        tasks.push(CloneTask::Visit(arg));
                    }
                    Self::Asin(a) => {
                        tasks.push(CloneTask::Build(CloneOp::Asin));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Acos(a) => {
                        tasks.push(CloneTask::Build(CloneOp::Acos));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Atan(a) => {
                        tasks.push(CloneTask::Build(CloneOp::Atan));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Atan2(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Atan2));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Pow(a, b) => {
                        tasks.push(CloneTask::Build(CloneOp::Pow));
                        tasks.push(CloneTask::Visit(b));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Sqrt(a) => {
                        tasks.push(CloneTask::Build(CloneOp::Sqrt));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Exp(a) => {
                        tasks.push(CloneTask::Build(CloneOp::Exp));
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::Log(a, opt_b) => {
                        tasks.push(CloneTask::Build(CloneOp::Log(opt_b.is_some())));
                        if let Some(b) = opt_b {
                            tasks.push(CloneTask::Visit(b));
                        }
                        tasks.push(CloneTask::Visit(a));
                    }
                    Self::ClampNonNegative(a) => {
                        tasks.push(CloneTask::Build(CloneOp::ClampNonNegative));
                        tasks.push(CloneTask::Visit(a));
                    }
                },
                CloneTask::Build(op) => {
                    let built = match op {
                        CloneOp::Min(n) => Self::Min(vals.split_off(vals.len() - n)),
                        CloneOp::Max(n) => Self::Max(vals.split_off(vals.len() - n)),
                        CloneOp::Hypot(n) => Self::Hypot(vals.split_off(vals.len() - n)),
                        CloneOp::Clamp => {
                            let c = vals.pop().expect("clamp hi");
                            let b = vals.pop().expect("clamp pref");
                            let a = vals.pop().expect("clamp lo");
                            Self::Clamp(Box::new(a), Box::new(b), Box::new(c))
                        }
                        CloneOp::Add => {
                            let b = vals.pop().expect("add rhs");
                            let a = vals.pop().expect("add lhs");
                            Self::Add(Box::new(a), Box::new(b))
                        }
                        CloneOp::Sub => {
                            let b = vals.pop().expect("sub rhs");
                            let a = vals.pop().expect("sub lhs");
                            Self::Sub(Box::new(a), Box::new(b))
                        }
                        CloneOp::Scale(s) => Self::Scale(Box::new(vals.pop().expect("scale")), s),
                        CloneOp::Mul => {
                            let b = vals.pop().expect("mul rhs");
                            let a = vals.pop().expect("mul lhs");
                            Self::Mul(Box::new(a), Box::new(b))
                        }
                        CloneOp::Div => {
                            let b = vals.pop().expect("div rhs");
                            let a = vals.pop().expect("div lhs");
                            Self::Div(Box::new(a), Box::new(b))
                        }
                        CloneOp::Abs => Self::Abs(Box::new(vals.pop().expect("abs"))),
                        CloneOp::Sign => Self::Sign(Box::new(vals.pop().expect("sign"))),
                        CloneOp::Round(s) => {
                            let b = vals.pop().expect("round step");
                            let a = vals.pop().expect("round val");
                            Self::Round(s, Box::new(a), Box::new(b))
                        }
                        CloneOp::Mod => {
                            let b = vals.pop().expect("mod rhs");
                            let a = vals.pop().expect("mod lhs");
                            Self::Mod(Box::new(a), Box::new(b))
                        }
                        CloneOp::Rem => {
                            let b = vals.pop().expect("rem rhs");
                            let a = vals.pop().expect("rem lhs");
                            Self::Rem(Box::new(a), Box::new(b))
                        }
                        CloneOp::Sin(is_deg) => Self::Sin {
                            arg: Box::new(vals.pop().expect("sin")),
                            is_deg,
                        },
                        CloneOp::Cos(is_deg) => Self::Cos {
                            arg: Box::new(vals.pop().expect("cos")),
                            is_deg,
                        },
                        CloneOp::Tan(is_deg) => Self::Tan {
                            arg: Box::new(vals.pop().expect("tan")),
                            is_deg,
                        },
                        CloneOp::Asin => Self::Asin(Box::new(vals.pop().expect("asin"))),
                        CloneOp::Acos => Self::Acos(Box::new(vals.pop().expect("acos"))),
                        CloneOp::Atan => Self::Atan(Box::new(vals.pop().expect("atan"))),
                        CloneOp::Atan2 => {
                            let x = vals.pop().expect("atan2 x");
                            let y = vals.pop().expect("atan2 y");
                            Self::Atan2(Box::new(y), Box::new(x))
                        }
                        CloneOp::Pow => {
                            let b = vals.pop().expect("pow rhs");
                            let a = vals.pop().expect("pow lhs");
                            Self::Pow(Box::new(a), Box::new(b))
                        }
                        CloneOp::Sqrt => Self::Sqrt(Box::new(vals.pop().expect("sqrt"))),
                        CloneOp::Exp => Self::Exp(Box::new(vals.pop().expect("exp"))),
                        CloneOp::Log(has_base) => {
                            let b = has_base.then(|| Box::new(vals.pop().expect("log base")));
                            let a = vals.pop().expect("log arg");
                            Self::Log(Box::new(a), b)
                        }
                        CloneOp::ClampNonNegative => {
                            Self::ClampNonNegative(Box::new(vals.pop().expect("clamp_nn")))
                        }
                    };
                    vals.push(built);
                }
            }
        }
        vals.pop().expect("root cloned value")
    }
}

impl PartialEq for DeferredMathNode {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((lhs, rhs)) = stack.pop() {
            match (lhs, rhs) {
                (Self::Number(a), Self::Number(b))
                | (Self::PxExact(a), Self::PxExact(b))
                | (Self::PercentExact(a), Self::PercentExact(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::Px(a), Self::Px(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (Self::Percent(a), Self::Percent(b)) => {
                    if a != b {
                        return false;
                    }
                }
                (
                    Self::Linear {
                        percent: p1,
                        px: x1,
                    },
                    Self::Linear {
                        percent: p2,
                        px: x2,
                    },
                ) => {
                    if p1 != p2 || x1 != x2 {
                        return false;
                    }
                }
                (Self::Min(a), Self::Min(b))
                | (Self::Max(a), Self::Max(b))
                | (Self::Hypot(a), Self::Hypot(b)) => {
                    if a.len() != b.len() {
                        return false;
                    }
                    for (x, y) in a.iter().zip(b.iter()) {
                        stack.push((x, y));
                    }
                }
                (Self::Clamp(a1, b1, c1), Self::Clamp(a2, b2, c2)) => {
                    stack.push((c1, c2));
                    stack.push((b1, b2));
                    stack.push((a1, a2));
                }
                (Self::Add(a1, b1), Self::Add(a2, b2))
                | (Self::Sub(a1, b1), Self::Sub(a2, b2))
                | (Self::Mul(a1, b1), Self::Mul(a2, b2))
                | (Self::Div(a1, b1), Self::Div(a2, b2))
                | (Self::Mod(a1, b1), Self::Mod(a2, b2))
                | (Self::Rem(a1, b1), Self::Rem(a2, b2))
                | (Self::Atan2(a1, b1), Self::Atan2(a2, b2))
                | (Self::Pow(a1, b1), Self::Pow(a2, b2)) => {
                    stack.push((b1, b2));
                    stack.push((a1, a2));
                }
                (Self::Scale(a1, s1), Self::Scale(a2, s2)) => {
                    if s1 != s2 {
                        return false;
                    }
                    stack.push((a1, a2));
                }
                (Self::Round(s1, a1, b1), Self::Round(s2, a2, b2)) => {
                    if s1 != s2 {
                        return false;
                    }
                    stack.push((b1, b2));
                    stack.push((a1, a2));
                }
                (
                    Self::Sin {
                        arg: a1,
                        is_deg: d1,
                    },
                    Self::Sin {
                        arg: a2,
                        is_deg: d2,
                    },
                )
                | (
                    Self::Cos {
                        arg: a1,
                        is_deg: d1,
                    },
                    Self::Cos {
                        arg: a2,
                        is_deg: d2,
                    },
                )
                | (
                    Self::Tan {
                        arg: a1,
                        is_deg: d1,
                    },
                    Self::Tan {
                        arg: a2,
                        is_deg: d2,
                    },
                ) => {
                    if d1 != d2 {
                        return false;
                    }
                    stack.push((a1, a2));
                }
                (Self::Abs(a1), Self::Abs(a2))
                | (Self::Sign(a1), Self::Sign(a2))
                | (Self::Asin(a1), Self::Asin(a2))
                | (Self::Acos(a1), Self::Acos(a2))
                | (Self::Atan(a1), Self::Atan(a2))
                | (Self::Sqrt(a1), Self::Sqrt(a2))
                | (Self::Exp(a1), Self::Exp(a2))
                | (Self::ClampNonNegative(a1), Self::ClampNonNegative(a2)) => {
                    stack.push((a1, a2));
                }
                (Self::Log(a1, b1), Self::Log(a2, b2)) => {
                    match (b1, b2) {
                        (Some(x), Some(y)) => stack.push((x, y)),
                        (None, None) => {}
                        _ => return false,
                    }
                    stack.push((a1, a2));
                }
                _ => return false,
            }
        }
        true
    }
}

impl Eq for DeferredMathNode {}

impl Hash for DeferredMathNode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            std::mem::discriminant(node).hash(state);
            match node {
                Self::Number(n) | Self::PxExact(n) | Self::PercentExact(n) => n.hash(state),
                Self::Px(p) => p.hash(state),
                Self::Percent(p) => p.hash(state),
                Self::Linear { percent, px } => {
                    percent.hash(state);
                    px.hash(state);
                }
                Self::Min(items) | Self::Max(items) | Self::Hypot(items) => {
                    items.len().hash(state);
                    for item in items.iter().rev() {
                        stack.push(item);
                    }
                }
                Self::Clamp(a, b, c) => {
                    stack.push(c);
                    stack.push(b);
                    stack.push(a);
                }
                Self::Add(a, b)
                | Self::Sub(a, b)
                | Self::Mul(a, b)
                | Self::Div(a, b)
                | Self::Mod(a, b)
                | Self::Rem(a, b)
                | Self::Atan2(a, b)
                | Self::Pow(a, b) => {
                    stack.push(b);
                    stack.push(a);
                }
                Self::Scale(a, s) => {
                    s.hash(state);
                    stack.push(a);
                }
                Self::Round(s, a, b) => {
                    s.hash(state);
                    stack.push(b);
                    stack.push(a);
                }
                Self::Sin { arg, is_deg }
                | Self::Cos { arg, is_deg }
                | Self::Tan { arg, is_deg } => {
                    is_deg.hash(state);
                    stack.push(arg);
                }
                Self::Abs(a)
                | Self::Sign(a)
                | Self::Asin(a)
                | Self::Acos(a)
                | Self::Atan(a)
                | Self::Sqrt(a)
                | Self::Exp(a)
                | Self::ClampNonNegative(a) => {
                    stack.push(a);
                }
                Self::Log(a, opt_b) => {
                    opt_b.is_some().hash(state);
                    if let Some(b) = opt_b {
                        stack.push(b);
                    }
                    stack.push(a);
                }
            }
        }
    }
}

impl fmt::Debug for DeferredMathNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeferredMathNode({:?})", self.to_css_string())
    }
}

enum EvalOp {
    Min(usize),
    Max(usize),
    Hypot(usize),
    Clamp,
    Add,
    Sub,
    Scale(f64),
    Mul,
    Div,
    Abs,
    Sign,
    Round(RoundStrategy),
    Mod,
    Rem,
    Sin(bool),
    Cos(bool),
    Tan(bool),
    Asin,
    Acos,
    Atan,
    Atan2,
    Pow,
    Sqrt,
    Exp,
    Log(bool),
    ClampNonNegative,
}

enum EvalTask<'a> {
    Visit(&'a DeferredMathNode),
    Reduce(EvalOp),
}

enum FmtTask<'a> {
    Node(&'a DeferredMathNode),
    Static(&'static str),
    Owned(String),
}

impl DeferredMathNode {
    /// 迭代统计 AST 节点总数（超过 `limit` 即早停返回 `limit + 1`）。
    pub(crate) fn node_count_capped(&self, limit: usize) -> usize {
        let mut stack = vec![self];
        let mut count = 0usize;
        while let Some(node) = stack.pop() {
            count += 1;
            if count > limit {
                return count;
            }
            match node {
                Self::Number(_)
                | Self::Px(_)
                | Self::PxExact(_)
                | Self::Percent(_)
                | Self::PercentExact(_)
                | Self::Linear { .. } => {}
                Self::Min(items) | Self::Max(items) | Self::Hypot(items) => {
                    for item in items {
                        stack.push(item);
                    }
                }
                Self::Clamp(a, b, c) => {
                    stack.push(a);
                    stack.push(b);
                    stack.push(c);
                }
                Self::Add(a, b)
                | Self::Sub(a, b)
                | Self::Mul(a, b)
                | Self::Div(a, b)
                | Self::Round(_, a, b)
                | Self::Mod(a, b)
                | Self::Rem(a, b)
                | Self::Atan2(a, b)
                | Self::Pow(a, b) => {
                    stack.push(a);
                    stack.push(b);
                }
                Self::Scale(a, _)
                | Self::Abs(a)
                | Self::Sign(a)
                | Self::Sin { arg: a, .. }
                | Self::Cos { arg: a, .. }
                | Self::Tan { arg: a, .. }
                | Self::Asin(a)
                | Self::Acos(a)
                | Self::Atan(a)
                | Self::Sqrt(a)
                | Self::Exp(a)
                | Self::ClampNonNegative(a) => {
                    stack.push(a);
                }
                Self::Log(a, opt_b) => {
                    stack.push(a);
                    if let Some(b) = opt_b {
                        stack.push(b);
                    }
                }
            }
        }
        count
    }

    /// 迭代求值延迟数学树，避免深层表达式溢出调用栈。
    pub(crate) fn evaluate_px(&self, percent_basis_px: f64) -> f64 {
        let mut tasks = vec![EvalTask::Visit(self)];
        let mut vals: Vec<f64> = Vec::new();
        while let Some(task) = tasks.pop() {
            match task {
                EvalTask::Visit(node) => match node {
                    Self::Number(n) => vals.push(n.to_f64()),
                    Self::Px(px) => vals.push(px.to_f64_px()),
                    Self::PxExact(px) => vals.push(px.to_f64()),
                    Self::Percent(pct) => {
                        vals.push(percent_basis_px * pct.to_f64_percent() / 100.0);
                    }
                    Self::PercentExact(pct) => vals.push(percent_basis_px * pct.to_f64() / 100.0),
                    Self::Linear { percent, px } => vals
                        .push(percent_basis_px * percent.to_f64_percent() / 100.0 + px.to_f64_px()),
                    Self::Min(items) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Min(items.len())));
                        for item in items.iter().rev() {
                            tasks.push(EvalTask::Visit(item));
                        }
                    }
                    Self::Max(items) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Max(items.len())));
                        for item in items.iter().rev() {
                            tasks.push(EvalTask::Visit(item));
                        }
                    }
                    Self::Hypot(items) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Hypot(items.len())));
                        for item in items.iter().rev() {
                            tasks.push(EvalTask::Visit(item));
                        }
                    }
                    Self::Clamp(lo, pref, hi) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Clamp));
                        tasks.push(EvalTask::Visit(hi));
                        tasks.push(EvalTask::Visit(pref));
                        tasks.push(EvalTask::Visit(lo));
                    }
                    Self::Add(a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Add));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Sub(a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Sub));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Scale(inner, s) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Scale(s.to_f64())));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Mul(a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Mul));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Div(a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Div));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Abs(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Abs));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Sign(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Sign));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Round(strategy, a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Round(*strategy)));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Mod(a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Mod));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Rem(a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Rem));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Sin { arg, is_deg } => {
                        tasks.push(EvalTask::Reduce(EvalOp::Sin(*is_deg)));
                        tasks.push(EvalTask::Visit(arg));
                    }
                    Self::Cos { arg, is_deg } => {
                        tasks.push(EvalTask::Reduce(EvalOp::Cos(*is_deg)));
                        tasks.push(EvalTask::Visit(arg));
                    }
                    Self::Tan { arg, is_deg } => {
                        tasks.push(EvalTask::Reduce(EvalOp::Tan(*is_deg)));
                        tasks.push(EvalTask::Visit(arg));
                    }
                    Self::Asin(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Asin));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Acos(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Acos));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Atan(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Atan));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Atan2(y, x) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Atan2));
                        tasks.push(EvalTask::Visit(x));
                        tasks.push(EvalTask::Visit(y));
                    }
                    Self::Pow(a, b) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Pow));
                        tasks.push(EvalTask::Visit(b));
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::Sqrt(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Sqrt));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Exp(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Exp));
                        tasks.push(EvalTask::Visit(inner));
                    }
                    Self::Log(a, base) => {
                        tasks.push(EvalTask::Reduce(EvalOp::Log(base.is_some())));
                        if let Some(b) = base {
                            tasks.push(EvalTask::Visit(b));
                        }
                        tasks.push(EvalTask::Visit(a));
                    }
                    Self::ClampNonNegative(inner) => {
                        tasks.push(EvalTask::Reduce(EvalOp::ClampNonNegative));
                        tasks.push(EvalTask::Visit(inner));
                    }
                },
                EvalTask::Reduce(op) => {
                    let res = match op {
                        EvalOp::Min(n) => {
                            let start = vals.len() - n;
                            let v = vals[start..]
                                .iter()
                                .copied()
                                .reduce(super::calc_eval::f64_min_css)
                                .unwrap_or(f64::NAN);
                            vals.truncate(start);
                            v
                        }
                        EvalOp::Max(n) => {
                            let start = vals.len() - n;
                            let v = vals[start..]
                                .iter()
                                .copied()
                                .reduce(super::calc_eval::f64_max_css)
                                .unwrap_or(f64::NAN);
                            vals.truncate(start);
                            v
                        }
                        EvalOp::Hypot(n) => {
                            let start = vals.len() - n;
                            let v = super::calc_eval::css_hypot(vals[start..].iter().copied());
                            vals.truncate(start);
                            v
                        }
                        EvalOp::Clamp => {
                            let h = vals.pop().unwrap_or(f64::NAN);
                            let v = vals.pop().unwrap_or(f64::NAN);
                            let l = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::f64_max_css(l, super::calc_eval::f64_min_css(v, h))
                        }
                        EvalOp::Add => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            a + b
                        }
                        EvalOp::Sub => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            a - b
                        }
                        EvalOp::Scale(s) => vals.pop().unwrap_or(f64::NAN) * s,
                        EvalOp::Mul => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            a * b
                        }
                        EvalOp::Div => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            a / b
                        }
                        EvalOp::Abs => vals.pop().unwrap_or(f64::NAN).abs(),
                        EvalOp::Sign => {
                            let x = vals.pop().unwrap_or(f64::NAN);
                            if x.is_nan() {
                                f64::NAN
                            } else if x > 0.0 {
                                1.0
                            } else if x < 0.0 {
                                -1.0
                            } else {
                                x
                            }
                        }
                        EvalOp::Round(strategy) => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_round(strategy, a, b)
                        }
                        EvalOp::Mod => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_mod_rem(false, a, b)
                        }
                        EvalOp::Rem => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_mod_rem(true, a, b)
                        }
                        EvalOp::Sin(is_deg) => {
                            let x = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_sin_deg(if is_deg {
                                x
                            } else {
                                super::calc_eval::css_rad_to_deg_safe(x)
                            })
                        }
                        EvalOp::Cos(is_deg) => {
                            let x = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_cos_deg(if is_deg {
                                x
                            } else {
                                super::calc_eval::css_rad_to_deg_safe(x)
                            })
                        }
                        EvalOp::Tan(is_deg) => {
                            let x = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_tan_deg(if is_deg {
                                x
                            } else {
                                super::calc_eval::css_rad_to_deg_safe(x)
                            })
                        }
                        EvalOp::Asin => vals.pop().unwrap_or(f64::NAN).asin().to_degrees(),
                        EvalOp::Acos => vals.pop().unwrap_or(f64::NAN).acos().to_degrees(),
                        EvalOp::Atan => vals.pop().unwrap_or(f64::NAN).atan().to_degrees(),
                        EvalOp::Atan2 => {
                            let x = vals.pop().unwrap_or(f64::NAN);
                            let y = vals.pop().unwrap_or(f64::NAN);
                            y.atan2(x).to_degrees()
                        }
                        EvalOp::Pow => {
                            let b = vals.pop().unwrap_or(f64::NAN);
                            let a = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_pow(a, b)
                        }
                        EvalOp::Sqrt => vals.pop().unwrap_or(f64::NAN).sqrt(),
                        EvalOp::Exp => vals.pop().unwrap_or(f64::NAN).exp(),
                        EvalOp::Log(has_base) => {
                            let b = has_base.then(|| vals.pop().unwrap_or(f64::NAN));
                            let a = vals.pop().unwrap_or(f64::NAN);
                            super::calc_eval::css_log(a, b)
                        }
                        EvalOp::ClampNonNegative => {
                            let v = vals.pop().unwrap_or(f64::NAN);
                            if v.is_nan() || v < 0.0 { 0.0 } else { v }
                        }
                    };
                    vals.push(res);
                }
            }
        }
        vals.pop().unwrap_or(f64::NAN)
    }

    pub(crate) fn to_css_string(&self) -> String {
        self.try_to_css_string_bounded(usize::MAX)
            .unwrap_or_else(|| "0px".to_owned())
    }

    /// 迭代格式化为 CSS 字符串；若长度超过 `max_bytes` 立即早停返回 `None`。
    pub(crate) fn try_to_css_string_bounded(&self, max_bytes: usize) -> Option<String> {
        if let Some(canon) = super::math_canonical::CanonMathNode::from_deferred(self) {
            let s = canon.format_standalone();
            return (s.len() <= max_bytes).then_some(s);
        }
        let mut out = String::new();
        let mut stack = vec![FmtTask::Node(self)];
        while let Some(task) = stack.pop() {
            match task {
                FmtTask::Static(s) => out.push_str(s),
                FmtTask::Owned(s) => out.push_str(&s),
                FmtTask::Node(node) => match node {
                    Self::Number(n) => {
                        out.push_str(&super::calc_eval::format_calc_number(n.to_f64()));
                    }
                    Self::Px(px) => {
                        out.push_str(&super::calc_eval::format_css_px(px.to_f64_px()));
                    }
                    Self::PxExact(px) => {
                        let v = px.to_f64();
                        if v.is_finite() {
                            out.push_str(&super::calc_eval::format_css_number(v));
                            out.push_str("px");
                        } else {
                            out.push_str("calc(");
                            out.push_str(&super::calc_eval::format_calc_number(v));
                            out.push_str(" * 1px)");
                        }
                    }
                    Self::Percent(pct) => {
                        out.push_str(&super::calc_eval::format_css_number(pct.to_f64_percent()));
                        out.push('%');
                    }
                    Self::PercentExact(pct) => {
                        let v = pct.to_f64();
                        if v.is_finite() {
                            out.push_str(&super::calc_eval::format_css_number(v));
                            out.push('%');
                        } else {
                            out.push_str("calc(");
                            out.push_str(&super::calc_eval::format_calc_number(v));
                            out.push_str(" * 1%)");
                        }
                    }
                    Self::Linear { percent, px } => {
                        out.push_str(&super::calc_eval::format_length_percentage(
                            LengthPercentage::Calc {
                                percent: *percent,
                                px: *px,
                            },
                        ));
                    }
                    Self::Min(items) => {
                        out.push_str("min(");
                        stack.push(FmtTask::Static(")"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(FmtTask::Node(item));
                            if idx > 0 {
                                stack.push(FmtTask::Static(", "));
                            }
                        }
                    }
                    Self::Max(items) => {
                        out.push_str("max(");
                        stack.push(FmtTask::Static(")"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(FmtTask::Node(item));
                            if idx > 0 {
                                stack.push(FmtTask::Static(", "));
                            }
                        }
                    }
                    Self::Hypot(items) => {
                        out.push_str("hypot(");
                        stack.push(FmtTask::Static(")"));
                        for (idx, item) in items.iter().enumerate().rev() {
                            stack.push(FmtTask::Node(item));
                            if idx > 0 {
                                stack.push(FmtTask::Static(", "));
                            }
                        }
                    }
                    Self::Clamp(lo, pref, hi) => {
                        out.push_str("clamp(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(hi));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(pref));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(lo));
                    }
                    Self::Add(a, b) => {
                        out.push_str("calc(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(" + "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Sub(a, b) => {
                        out.push_str("calc(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(" - "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Scale(inner, s) => {
                        out.push_str("calc(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Owned(super::calc_eval::format_calc_number(
                            s.to_f64(),
                        )));
                        stack.push(FmtTask::Static(" * "));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Mul(a, b) => {
                        out.push_str("calc(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(" * "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Div(a, b) => {
                        out.push_str("calc(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(" / "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Abs(inner) => {
                        out.push_str("abs(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Sign(inner) => {
                        out.push_str("sign(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Round(strategy, a, b) => {
                        let kw = match strategy {
                            RoundStrategy::Nearest => "",
                            RoundStrategy::Up => "up, ",
                            RoundStrategy::Down => "down, ",
                            RoundStrategy::ToZero => "to-zero, ",
                        };
                        out.push_str("round(");
                        out.push_str(kw);
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Mod(a, b) => {
                        out.push_str("mod(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Rem(a, b) => {
                        out.push_str("rem(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Sin { arg, is_deg } => {
                        if *is_deg {
                            out.push_str("sin(calc(");
                            stack.push(FmtTask::Static(" * 1deg))"));
                        } else {
                            out.push_str("sin(");
                            stack.push(FmtTask::Static(")"));
                        }
                        stack.push(FmtTask::Node(arg));
                    }
                    Self::Cos { arg, is_deg } => {
                        if *is_deg {
                            out.push_str("cos(calc(");
                            stack.push(FmtTask::Static(" * 1deg))"));
                        } else {
                            out.push_str("cos(");
                            stack.push(FmtTask::Static(")"));
                        }
                        stack.push(FmtTask::Node(arg));
                    }
                    Self::Tan { arg, is_deg } => {
                        if *is_deg {
                            out.push_str("tan(calc(");
                            stack.push(FmtTask::Static(" * 1deg))"));
                        } else {
                            out.push_str("tan(");
                            stack.push(FmtTask::Static(")"));
                        }
                        stack.push(FmtTask::Node(arg));
                    }
                    Self::Asin(inner) => {
                        out.push_str("calc(asin(");
                        stack.push(FmtTask::Static(") / 1deg)"));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Acos(inner) => {
                        out.push_str("calc(acos(");
                        stack.push(FmtTask::Static(") / 1deg)"));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Atan(inner) => {
                        out.push_str("calc(atan(");
                        stack.push(FmtTask::Static(") / 1deg)"));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Atan2(y, x) => {
                        out.push_str("calc(atan2(");
                        stack.push(FmtTask::Static(") / 1deg)"));
                        stack.push(FmtTask::Node(x));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(y));
                    }
                    Self::Pow(a, b) => {
                        out.push_str("pow(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Sqrt(inner) => {
                        out.push_str("sqrt(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Exp(inner) => {
                        out.push_str("exp(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(inner));
                    }
                    Self::Log(a, Some(b)) => {
                        out.push_str("log(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(b));
                        stack.push(FmtTask::Static(", "));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::Log(a, None) => {
                        out.push_str("log(");
                        stack.push(FmtTask::Static(")"));
                        stack.push(FmtTask::Node(a));
                    }
                    Self::ClampNonNegative(inner) => {
                        stack.push(FmtTask::Node(inner));
                    }
                },
            }
            if out.len() > max_bytes {
                return None;
            }
        }
        Some(out)
    }
}

/// 驻留后的混合长度/百分比数学表达式句柄（`Copy + Eq + Hash`，用于 `min()`/`max()`/`clamp()`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MathLengthId(u32);

struct MathLengthTable {
    by_node: HashMap<Arc<DeferredMathNode>, u32>,
    by_canon: HashMap<(bool, super::math_canonical::CanonMathNode), u32>,
    len: usize,
}

const _: () = assert!(256 * 64 == MAX_INTERNED_MATH_LENGTHS);
static MATH_LENGTH_SLAB: ChunkedSlab<Arc<DeferredMathNode>, 256, 64> = ChunkedSlab::new();
static MATH_LENGTHS: OnceLock<RwLock<MathLengthTable>> = OnceLock::new();

fn math_length_lock() -> &'static RwLock<MathLengthTable> {
    MATH_LENGTHS.get_or_init(|| {
        RwLock::new(MathLengthTable {
            by_node: HashMap::new(),
            by_canon: HashMap::new(),
            len: 0,
        })
    })
}

fn math_length_read() -> std::sync::RwLockReadGuard<'static, MathLengthTable> {
    math_length_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

fn math_length_write() -> std::sync::RwLockWriteGuard<'static, MathLengthTable> {
    math_length_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner)
}

impl MathLengthId {
    pub(crate) fn try_intern(node: DeferredMathNode) -> Option<Self> {
        if node.node_count_capped(MAX_MATH_LENGTH_NODES) > MAX_MATH_LENGTH_NODES {
            return None;
        }
        node.try_to_css_string_bounded(MAX_MATH_LENGTH_CSS_BYTES)?;
        let is_clamped = matches!(node, DeferredMathNode::ClampNonNegative(_));
        let canon_key =
            super::math_canonical::CanonMathNode::from_deferred(&node).map(|c| (is_clamped, c));
        {
            let table = math_length_read();
            if let Some(&id) = table.by_node.get(&node) {
                return Some(Self(id));
            }
            if let Some(ref key) = canon_key
                && let Some(&id) = table.by_canon.get(key)
            {
                return Some(Self(id));
            }
            if table.len >= MAX_INTERNED_MATH_LENGTHS {
                return None;
            }
        }
        let arc = Arc::new(node);
        let mut table = math_length_write();
        if let Some(&id) = table.by_node.get(&arc) {
            return Some(Self(id));
        }
        if let Some(ref key) = canon_key
            && let Some(&id) = table.by_canon.get(key)
        {
            return Some(Self(id));
        }
        if table.len >= MAX_INTERNED_MATH_LENGTHS {
            return None;
        }
        let id = table.len as u32;
        MATH_LENGTH_SLAB.set(id as usize, Arc::clone(&arc));
        table.len += 1;
        table.by_node.insert(arc, id);
        if let Some(key) = canon_key {
            table.by_canon.insert(key, id);
        }
        Some(Self(id))
    }

    #[cfg(all(test, feature = "runtime-css"))]
    pub(crate) fn contains_node(node: &DeferredMathNode) -> bool {
        let table = math_length_read();
        (0..table.len).any(|idx| {
            MATH_LENGTH_SLAB
                .get(idx)
                .is_some_and(|existing| existing.as_ref() == node)
        })
    }

    /// 按给定的百分比参照基数（像素）以全 `f64` 精度求值该数学表达式（按 CSS Values 4 将非有限结果钳制至有限像素范围；读路径无锁）。
    pub fn resolve_px_f64(self, percent_basis_px: f64) -> f64 {
        MATH_LENGTH_SLAB.get(self.0 as usize).map_or(0.0, |n| {
            let raw = n.evaluate_px(percent_basis_px);
            if raw.is_nan() {
                0.0
            } else {
                let max = f64::from(MAX_CSS_PX_VALUE);
                raw.clamp(-max, max)
            }
        })
    }

    /// 按给定的百分比参照基数（像素）求值该数学表达式（按 CSS Values 4 将非有限结果钳制至有限像素范围）。
    pub fn resolve_px(self, percent_basis_px: f32) -> f32 {
        self.resolve_px_f64(f64::from(percent_basis_px)) as f32
    }

    pub(crate) fn clone_node(self) -> Option<DeferredMathNode> {
        MATH_LENGTH_SLAB.get(self.0 as usize).map(|n| (**n).clone())
    }

    /// 格式化为标准 CSS `min(...)` / `max(...)` / `clamp(...)` 串。
    pub fn to_css_string(self) -> String {
        MATH_LENGTH_SLAB
            .get(self.0 as usize)
            .map_or_else(|| "0px".to_owned(), |n| n.to_css_string())
    }
}

impl fmt::Debug for MathLengthId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MathLengthId({:?})", self.to_css_string())
    }
}
