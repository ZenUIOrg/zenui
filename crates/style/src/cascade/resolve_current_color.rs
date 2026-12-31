//! `currentColor` 符号继承模板构造与规范序列化辅助。
//!
//! 按 CSS Color 4 / Backgrounds 3 / Text Decoration 3：在非 `color` 属性及已注册 `<color>`
//! 自定义属性上，`currentColor`（含省略阴影色、`color-mix(..., currentColor, ...)`、
//! 相对色 `rgb(from currentColor ...)`、`light-dark()` 折叠后的 `currentColor` 分支、
//! 渐变色标与 `drop-shadow()`）在计算值层保留符号引用，直至后代元素消费时按其自身 `color` 求值；
//! 而长度单位（如 `em`）与 `light-dark()` 配色方案分支在声明元素处即已锁定。

use std::sync::{Arc, OnceLock};

use zenui_css_value_parse::value::{
    CalcExpr, CalcMathArg, ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod,
    ListSeparator, Unit,
};

use super::calc_eval::{
    CalcContext, EvalQty, eval_calc_expr, eval_css_qty, format_calc_number, format_css_number,
};
use super::color_eval::{
    ColorEvalCtx, EvaluatedColor, RelChannelSlot, RelativeColorKind, color_space_css_name,
    eval_css_color, eval_mix_percentage, eval_rel_channel_static, extract_rel_origin_bindings,
    finish_relative_color, is_css_math_fn, lookup_rel_channel_slot, mix_evaluated_colors,
    parse_relative_color_kind, rel_space_spec, split_slash_alpha,
};
use super::color_spaces::{ExactColor, sanitize_bounded};
use super::resolve_current_color_compound::CompiledCompoundTemplate;
use super::shorthand::serialize_css_value_raw;
use super::types::{ColorRgba, ColorSchemePref, MathF64};

/// 预编译相对色数学函数实参（零字符串往返、`Eq + Hash`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RelCalcArg {
    Expr(RelCalcExpr),
    Keyword(Box<str>),
}

/// 预编译相对色通道数学表达式 AST：将通道关键字绑定为强类型槽位，直接实例化为 [`CalcExpr`]
/// 并交由 [`eval_calc_expr`] 求值，全程零 CSS 序列化与词法/语法重解析。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RelCalcExpr {
    Number(MathF64),
    Percentage(MathF64),
    Dimension {
        value: MathF64,
        unit: Unit,
    },
    Channel(RelChannelSlot),
    Neg(Box<Self>),
    Add(Box<Self>, Box<Self>),
    Sub(Box<Self>, Box<Self>),
    Mul(Box<Self>, Box<Self>),
    Div(Box<Self>, Box<Self>),
    Min(Vec<Self>),
    Max(Vec<Self>),
    Clamp(Box<Self>, Box<Self>, Box<Self>),
    MathFn {
        name: Box<str>,
        args: Vec<RelCalcArg>,
    },
}

impl RelCalcExpr {
    fn from_calc_expr(expr: &CalcExpr) -> Option<Self> {
        Self::from_calc_expr_depth(expr, 0)
    }

    fn from_calc_expr_depth(expr: &CalcExpr, depth: usize) -> Option<Self> {
        if depth > 128 {
            return None;
        }
        Some(match expr {
            CalcExpr::Number(n) => Self::Number(MathF64::from_f64(*n)),
            CalcExpr::Const(c) => Self::Number(MathF64::from_f64(c.value())),
            CalcExpr::Percentage(p) => Self::Percentage(MathF64::from_f64(*p)),
            CalcExpr::Dimension { value, unit } => Self::Dimension {
                value: MathF64::from_f64(*value),
                unit: unit.clone(),
            },
            CalcExpr::Neg(a) => Self::Neg(Box::new(Self::from_calc_expr_depth(a, depth + 1)?)),
            CalcExpr::Add(a, b) => Self::Add(
                Box::new(Self::from_calc_expr_depth(a, depth + 1)?),
                Box::new(Self::from_calc_expr_depth(b, depth + 1)?),
            ),
            CalcExpr::Sub(a, b) => Self::Sub(
                Box::new(Self::from_calc_expr_depth(a, depth + 1)?),
                Box::new(Self::from_calc_expr_depth(b, depth + 1)?),
            ),
            CalcExpr::Mul(a, b) => Self::Mul(
                Box::new(Self::from_calc_expr_depth(a, depth + 1)?),
                Box::new(Self::from_calc_expr_depth(b, depth + 1)?),
            ),
            CalcExpr::Div(a, b) => Self::Div(
                Box::new(Self::from_calc_expr_depth(a, depth + 1)?),
                Box::new(Self::from_calc_expr_depth(b, depth + 1)?),
            ),
            CalcExpr::Min(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(Self::from_calc_expr_depth(item, depth + 1)?);
                }
                Self::Min(out)
            }
            CalcExpr::Max(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(Self::from_calc_expr_depth(item, depth + 1)?);
                }
                Self::Max(out)
            }
            CalcExpr::Clamp(a, b, c) => Self::Clamp(
                Box::new(Self::from_calc_expr_depth(a, depth + 1)?),
                Box::new(Self::from_calc_expr_depth(b, depth + 1)?),
                Box::new(Self::from_calc_expr_depth(c, depth + 1)?),
            ),
            CalcExpr::MathFn { name, args } => {
                let mut out = Vec::with_capacity(args.len());
                for arg in args {
                    out.push(match arg {
                        CalcMathArg::Expr(e) => {
                            RelCalcArg::Expr(Self::from_calc_expr_depth(e, depth + 1)?)
                        }
                        CalcMathArg::Keyword(k) => {
                            RelCalcArg::Keyword(k.to_ascii_lowercase().into_boxed_str())
                        }
                    });
                }
                Self::MathFn {
                    name: name.to_ascii_lowercase().into_boxed_str(),
                    args: out,
                }
            }
            CalcExpr::SizeKeyword | CalcExpr::Var { .. } => return None,
        })
    }

    fn freeze_lengths(&self, calc: &CalcContext) -> Self {
        match self {
            Self::Dimension { value, unit } => {
                if let Some(EvalQty::Px(px)) = eval_css_qty(
                    &CssValue::Dimension {
                        value: value.to_f64(),
                        unit: unit.clone(),
                    },
                    calc,
                ) {
                    Self::Dimension {
                        value: MathF64::from_f64(px),
                        unit: Unit::Px,
                    }
                } else {
                    self.clone()
                }
            }
            Self::Neg(a) => Self::Neg(Box::new(a.freeze_lengths(calc))),
            Self::Add(a, b) => Self::Add(
                Box::new(a.freeze_lengths(calc)),
                Box::new(b.freeze_lengths(calc)),
            ),
            Self::Sub(a, b) => Self::Sub(
                Box::new(a.freeze_lengths(calc)),
                Box::new(b.freeze_lengths(calc)),
            ),
            Self::Mul(a, b) => Self::Mul(
                Box::new(a.freeze_lengths(calc)),
                Box::new(b.freeze_lengths(calc)),
            ),
            Self::Div(a, b) => Self::Div(
                Box::new(a.freeze_lengths(calc)),
                Box::new(b.freeze_lengths(calc)),
            ),
            Self::Min(items) => Self::Min(items.iter().map(|i| i.freeze_lengths(calc)).collect()),
            Self::Max(items) => Self::Max(items.iter().map(|i| i.freeze_lengths(calc)).collect()),
            Self::Clamp(a, b, c) => Self::Clamp(
                Box::new(a.freeze_lengths(calc)),
                Box::new(b.freeze_lengths(calc)),
                Box::new(c.freeze_lengths(calc)),
            ),
            Self::MathFn { name, args } => Self::MathFn {
                name: name.clone(),
                args: args
                    .iter()
                    .map(|arg| match arg {
                        RelCalcArg::Expr(e) => RelCalcArg::Expr(e.freeze_lengths(calc)),
                        RelCalcArg::Keyword(k) => RelCalcArg::Keyword(k.clone()),
                    })
                    .collect(),
            },
            Self::Number(_) | Self::Percentage(_) | Self::Channel(_) => self.clone(),
        }
    }

    fn instantiate(&self, vals: [Option<f64>; 3], alpha: Option<f64>) -> CalcExpr {
        match self {
            Self::Number(n) => CalcExpr::Number(n.to_f64()),
            Self::Percentage(p) => CalcExpr::Percentage(p.to_f64()),
            Self::Dimension { value, unit } => CalcExpr::Dimension {
                value: value.to_f64(),
                unit: unit.clone(),
            },
            Self::Channel(slot) => {
                // CSS Color 5: 相对色 `calc()` 中的 `none` 缺失通道按 `0` 参与运算。
                let bound = match slot {
                    RelChannelSlot::C0 => vals[0],
                    RelChannelSlot::C1 => vals[1],
                    RelChannelSlot::C2 => vals[2],
                    RelChannelSlot::Alpha => alpha,
                };
                CalcExpr::Number(bound.unwrap_or(0.0))
            }
            Self::Neg(a) => CalcExpr::Neg(Box::new(a.instantiate(vals, alpha))),
            Self::Add(a, b) => CalcExpr::Add(
                Box::new(a.instantiate(vals, alpha)),
                Box::new(b.instantiate(vals, alpha)),
            ),
            Self::Sub(a, b) => CalcExpr::Sub(
                Box::new(a.instantiate(vals, alpha)),
                Box::new(b.instantiate(vals, alpha)),
            ),
            Self::Mul(a, b) => CalcExpr::Mul(
                Box::new(a.instantiate(vals, alpha)),
                Box::new(b.instantiate(vals, alpha)),
            ),
            Self::Div(a, b) => CalcExpr::Div(
                Box::new(a.instantiate(vals, alpha)),
                Box::new(b.instantiate(vals, alpha)),
            ),
            Self::Min(items) => {
                CalcExpr::Min(items.iter().map(|i| i.instantiate(vals, alpha)).collect())
            }
            Self::Max(items) => {
                CalcExpr::Max(items.iter().map(|i| i.instantiate(vals, alpha)).collect())
            }
            Self::Clamp(a, b, c) => CalcExpr::Clamp(
                Box::new(a.instantiate(vals, alpha)),
                Box::new(b.instantiate(vals, alpha)),
                Box::new(c.instantiate(vals, alpha)),
            ),
            Self::MathFn { name, args } => CalcExpr::MathFn {
                name: name.to_string(),
                args: args
                    .iter()
                    .map(|arg| match arg {
                        RelCalcArg::Expr(e) => CalcMathArg::Expr(e.instantiate(vals, alpha)),
                        RelCalcArg::Keyword(k) => CalcMathArg::Keyword(k.to_string()),
                    })
                    .collect(),
            },
        }
    }

    pub(crate) fn eval_with_bindings(
        &self,
        vals: [Option<f64>; 3],
        alpha: Option<f64>,
        pct_ref: f64,
        as_angle: bool,
        calc: &CalcContext,
    ) -> Option<f64> {
        let expr = self.instantiate(vals, alpha);
        match eval_calc_expr(&expr, calc)? {
            EvalQty::Number(n) => Some(n),
            EvalQty::Percent(p) if !as_angle => Some(p * pct_ref / 100.0),
            EvalQty::Deg(d) if as_angle => Some(d),
            _ => None,
        }
    }
}

/// 将相对色通道中的 CSS Values 4 数学函数直接构造成 [`RelCalcExpr`]（零字符串格式化与解析）。
pub(crate) fn parse_rel_math_ast(
    fn_name: &str,
    args: &[CssValue],
    names: [&str; 3],
    depth: usize,
) -> Option<RelCalcExpr> {
    if depth > 64 {
        return None;
    }
    let flat_args = match args {
        [
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            },
        ] => items.as_slice(),
        _ => args,
    };
    let lower = fn_name.to_ascii_lowercase();
    match lower.as_str() {
        "calc" => {
            if flat_args.len() != 1 {
                return None;
            }
            parse_rel_sum(&flat_args[0], names, depth + 1)
        }
        "min" | "max" => {
            if flat_args.is_empty() || flat_args.len() > 64 {
                return None;
            }
            let mut out = Vec::with_capacity(flat_args.len());
            for arg in flat_args {
                out.push(parse_rel_sum(arg, names, depth + 1)?);
            }
            Some(if lower == "min" {
                RelCalcExpr::Min(out)
            } else {
                RelCalcExpr::Max(out)
            })
        }
        "clamp" => {
            if flat_args.len() != 3 {
                return None;
            }
            let is_none =
                |v: &CssValue| matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("none"));
            let min_e = if is_none(&flat_args[0]) {
                None
            } else {
                Some(parse_rel_sum(&flat_args[0], names, depth + 1)?)
            };
            let val_e = parse_rel_sum(&flat_args[1], names, depth + 1)?;
            let max_e = if is_none(&flat_args[2]) {
                None
            } else {
                Some(parse_rel_sum(&flat_args[2], names, depth + 1)?)
            };
            Some(match (min_e, max_e) {
                (Some(lo), Some(hi)) => {
                    RelCalcExpr::Clamp(Box::new(lo), Box::new(val_e), Box::new(hi))
                }
                (None, Some(hi)) => RelCalcExpr::Min(vec![val_e, hi]),
                (Some(lo), None) => RelCalcExpr::Max(vec![lo, val_e]),
                (None, None) => val_e,
            })
        }
        "round" => {
            let strategy = |v: &CssValue| -> Option<Box<str>> {
                let CssValue::Ident(id) = v else {
                    return None;
                };
                let s = id.to_ascii_lowercase();
                matches!(s.as_str(), "nearest" | "up" | "down" | "to-zero")
                    .then(|| s.into_boxed_str())
            };
            let out_args = match flat_args {
                [a] => vec![RelCalcArg::Expr(parse_rel_sum(a, names, depth + 1)?)],
                [a, b] => {
                    if let Some(kw) = strategy(a) {
                        vec![
                            RelCalcArg::Keyword(kw),
                            RelCalcArg::Expr(parse_rel_sum(b, names, depth + 1)?),
                        ]
                    } else {
                        vec![
                            RelCalcArg::Expr(parse_rel_sum(a, names, depth + 1)?),
                            RelCalcArg::Expr(parse_rel_sum(b, names, depth + 1)?),
                        ]
                    }
                }
                [a, b, c] => vec![
                    RelCalcArg::Keyword(strategy(a)?),
                    RelCalcArg::Expr(parse_rel_sum(b, names, depth + 1)?),
                    RelCalcArg::Expr(parse_rel_sum(c, names, depth + 1)?),
                ],
                _ => return None,
            };
            Some(RelCalcExpr::MathFn {
                name: "round".into(),
                args: out_args,
            })
        }
        "mod" | "rem" | "atan2" | "pow" => {
            if flat_args.len() != 2 {
                return None;
            }
            Some(RelCalcExpr::MathFn {
                name: lower.into_boxed_str(),
                args: vec![
                    RelCalcArg::Expr(parse_rel_sum(&flat_args[0], names, depth + 1)?),
                    RelCalcArg::Expr(parse_rel_sum(&flat_args[1], names, depth + 1)?),
                ],
            })
        }
        "log" => {
            if !(1..=2).contains(&flat_args.len()) {
                return None;
            }
            let mut out = Vec::with_capacity(flat_args.len());
            for arg in flat_args {
                out.push(RelCalcArg::Expr(parse_rel_sum(arg, names, depth + 1)?));
            }
            Some(RelCalcExpr::MathFn {
                name: "log".into(),
                args: out,
            })
        }
        "hypot" => {
            if flat_args.is_empty() || flat_args.len() > 64 {
                return None;
            }
            let mut out = Vec::with_capacity(flat_args.len());
            for arg in flat_args {
                out.push(RelCalcArg::Expr(parse_rel_sum(arg, names, depth + 1)?));
            }
            Some(RelCalcExpr::MathFn {
                name: "hypot".into(),
                args: out,
            })
        }
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "sqrt" | "exp" | "abs" | "sign" => {
            if flat_args.len() != 1 {
                return None;
            }
            Some(RelCalcExpr::MathFn {
                name: lower.into_boxed_str(),
                args: vec![RelCalcArg::Expr(parse_rel_sum(
                    &flat_args[0],
                    names,
                    depth + 1,
                )?)],
            })
        }
        _ => None,
    }
}

fn parse_rel_sum(val: &CssValue, names: [&str; 3], depth: usize) -> Option<RelCalcExpr> {
    if depth > 64 {
        return None;
    }
    let items: &[CssValue] = match val {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        _ => std::slice::from_ref(val),
    };
    let mut pos = 0usize;
    let lhs = parse_rel_sum_slice(items, &mut pos, names, depth)?;
    (pos == items.len()).then_some(lhs)
}

fn parse_rel_sum_slice(
    items: &[CssValue],
    pos: &mut usize,
    names: [&str; 3],
    depth: usize,
) -> Option<RelCalcExpr> {
    let mut lhs = parse_rel_product_slice(items, pos, names, depth)?;
    while let Some(CssValue::Delim(op @ ('+' | '-'))) = items.get(*pos) {
        *pos += 1;
        let rhs = parse_rel_product_slice(items, pos, names, depth)?;
        lhs = if *op == '+' {
            RelCalcExpr::Add(Box::new(lhs), Box::new(rhs))
        } else {
            RelCalcExpr::Sub(Box::new(lhs), Box::new(rhs))
        };
    }
    Some(lhs)
}

fn parse_rel_product_slice(
    items: &[CssValue],
    pos: &mut usize,
    names: [&str; 3],
    depth: usize,
) -> Option<RelCalcExpr> {
    let mut lhs = parse_rel_atom(items.get(*pos)?, names, depth)?;
    *pos += 1;
    while let Some(CssValue::Delim(op @ ('*' | '/'))) = items.get(*pos) {
        *pos += 1;
        let rhs = parse_rel_atom(items.get(*pos)?, names, depth)?;
        *pos += 1;
        lhs = if *op == '*' {
            RelCalcExpr::Mul(Box::new(lhs), Box::new(rhs))
        } else {
            RelCalcExpr::Div(Box::new(lhs), Box::new(rhs))
        };
    }
    Some(lhs)
}

fn parse_rel_atom(val: &CssValue, names: [&str; 3], depth: usize) -> Option<RelCalcExpr> {
    match val {
        CssValue::Number(n) => Some(RelCalcExpr::Number(MathF64::from_f64(*n))),
        CssValue::Percentage(p) => Some(RelCalcExpr::Percentage(MathF64::from_f64(*p))),
        CssValue::Dimension { value, unit } => Some(RelCalcExpr::Dimension {
            value: MathF64::from_f64(*value),
            unit: unit.clone(),
        }),
        CssValue::Ident(id) => {
            if let Some(slot) = lookup_rel_channel_slot(id, names) {
                return Some(RelCalcExpr::Channel(slot));
            }
            let c = match id.to_ascii_lowercase().as_str() {
                "pi" => std::f64::consts::PI,
                "e" => std::f64::consts::E,
                "infinity" => f64::INFINITY,
                "-infinity" => f64::NEG_INFINITY,
                "nan" => f64::NAN,
                _ => return None,
            };
            Some(RelCalcExpr::Number(MathF64::from_f64(c)))
        }
        CssValue::ParenBlock(inner) => parse_rel_sum(inner, names, depth + 1),
        CssValue::Function { name, args } if is_css_math_fn(name) => {
            parse_rel_math_ast(name, args, names, depth + 1)
        }
        CssValue::Calc(expr) => RelCalcExpr::from_calc_expr(expr),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CompiledRelChannel {
    None,
    Slot(RelChannelSlot),
    Literal(MathF64),
    Math {
        expr: RelCalcExpr,
        pct_ref: MathF64,
        as_angle: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CompiledColorNode {
    CurrentColor,
    Literal(ExactColor),
    ColorMix {
        space: ColorSpace,
        hue_method: Option<HueInterpolationMethod>,
        left: Box<Self>,
        left_pct: Option<MathF64>,
        right: Box<Self>,
        right_pct: Option<MathF64>,
    },
    Relative {
        kind: RelativeColorKind,
        origin: Box<Self>,
        channels: [CompiledRelChannel; 3],
        alpha: Option<CompiledRelChannel>,
    },
}

impl CompiledColorNode {
    fn eval_exact(&self, current_color: EvaluatedColor) -> Option<EvaluatedColor> {
        self.eval_exact_depth(current_color, 0)
    }

    fn eval_exact_depth(
        &self,
        current_color: EvaluatedColor,
        depth: usize,
    ) -> Option<EvaluatedColor> {
        if depth > 128 {
            return None;
        }
        match self {
            Self::CurrentColor => Some(current_color),
            Self::Literal(exact) => Some(exact.to_evaluated()),
            Self::ColorMix {
                space,
                hue_method,
                left,
                left_pct,
                right,
                right_pct,
            } => {
                let c1 = left.eval_exact_depth(current_color, depth + 1)?;
                let c2 = right.eval_exact_depth(current_color, depth + 1)?;
                mix_evaluated_colors(
                    *space,
                    *hue_method,
                    c1,
                    left_pct.map(MathF64::to_f64),
                    c2,
                    right_pct.map(MathF64::to_f64),
                )
            }
            Self::Relative {
                kind,
                origin,
                channels,
                alpha,
            } => {
                let origin_eval = origin.eval_exact_depth(current_color, depth + 1)?;
                let (vals, oalpha) = extract_rel_origin_bindings(*kind, origin_eval);
                let dummy_calc = super::decl_validate::dummy_calc_ctx();
                let eval_ch = |ch: &CompiledRelChannel| -> Option<Option<f64>> {
                    match ch {
                        CompiledRelChannel::None => Some(None),
                        CompiledRelChannel::Slot(slot) => Some(match slot {
                            RelChannelSlot::C0 => vals[0],
                            RelChannelSlot::C1 => vals[1],
                            RelChannelSlot::C2 => vals[2],
                            RelChannelSlot::Alpha => oalpha,
                        }),
                        CompiledRelChannel::Literal(v) => Some(Some(v.to_f64())),
                        CompiledRelChannel::Math {
                            expr,
                            pct_ref,
                            as_angle,
                        } => expr
                            .eval_with_bindings(
                                vals,
                                oalpha,
                                pct_ref.to_f64(),
                                *as_angle,
                                &dummy_calc,
                            )
                            .map(Some),
                    }
                };
                let raw = [
                    eval_ch(&channels[0])?,
                    eval_ch(&channels[1])?,
                    eval_ch(&channels[2])?,
                ];
                let a = match alpha {
                    None => oalpha,
                    Some(ch) => eval_ch(ch)?.map(|v| sanitize_bounded(v, 0.0, 1.0)),
                };
                Some(finish_relative_color(*kind, raw, a))
            }
        }
    }
}

/// 预编译的单个 `<color>` 符号 `currentColor` 表达式（在 `Resolve` 阶段冻结 `light-dark()`、系统色与相对长度）。
///
/// 采用内部强类型颜色 IR，绘制与继承重求值全程零 CSS 序列化与词法/语法重解析，并无损保留宽色域负通道。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CompiledCurrentColorExpr {
    css_text: Arc<str>,
    node: Arc<CompiledColorNode>,
}

impl CompiledCurrentColorExpr {
    /// 构造直接符号 `currentColor` 预编译表达式（复用全局静态节点，零堆分配）。
    #[must_use]
    pub fn direct_current_color() -> Self {
        static DIRECT: OnceLock<CompiledCurrentColorExpr> = OnceLock::new();
        DIRECT
            .get_or_init(|| Self {
                css_text: Arc::from("currentcolor"),
                node: Arc::new(CompiledColorNode::CurrentColor),
            })
            .clone()
    }

    /// 返回规范化后的 CSS 模板串。
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.css_text
    }

    /// 判断是否为裸 `currentColor` 引用（用于 `current_color_props` 标记）。
    #[must_use]
    pub(crate) fn is_direct_current_color(&self) -> bool {
        matches!(self.node.as_ref(), CompiledColorNode::CurrentColor)
    }

    /// 用给定的全精度 `currentColor` 求值为全精度 [`EvaluatedColor`]（供子元素继承与绘制共用）。
    pub(crate) fn eval_exact(&self, current_color: EvaluatedColor) -> Option<EvaluatedColor> {
        self.node.eval_exact(current_color)
    }

    /// 用给定的 `currentColor` RGBA8 值直接求值预编译颜色 IR（零 CSS 序列化与词法/语法重解析）。
    #[must_use]
    pub fn eval(&self, current_color: ColorRgba) -> Option<ColorRgba> {
        if self.is_direct_current_color() {
            return Some(current_color);
        }
        Some(
            self.eval_exact(EvaluatedColor::from_rgba8(current_color))?
                .to_rgba8(),
        )
    }
}

/// 内部保存的 `currentColor` 模板：单色属性保留预编译颜色 IR，复合属性（阴影/渐变/滤镜/滚动条色等）保留零解析类型化模板。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CurrentColorTemplate {
    CompiledColor(CompiledCurrentColorExpr),
    Compound(Arc<CompiledCompoundTemplate>),
}

impl CurrentColorTemplate {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::CompiledColor(expr) => expr.as_str(),
            Self::Compound(compound) => compound.as_str(),
        }
    }

    pub(crate) fn is_direct_current_color(&self) -> bool {
        matches!(self, Self::CompiledColor(expr) if expr.is_direct_current_color())
    }

    pub(crate) fn into_compiled_color(self) -> Option<CompiledCurrentColorExpr> {
        match self {
            Self::CompiledColor(expr) => Some(expr),
            Self::Compound(_) => None,
        }
    }
}

/// 检查 CSS 值 AST 中是否引用了 `currentColor`（显式迭代栈，零调用栈递归）。
pub(crate) fn css_value_contains_current_color(root: &CssValue) -> bool {
    let mut stack = vec![root];
    while let Some(val) = stack.pop() {
        match val {
            CssValue::Color(CssColor::CurrentColor(_)) => return true,
            CssValue::Ident(s) => {
                if s.eq_ignore_ascii_case("currentcolor") {
                    return true;
                }
            }
            CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
                stack.push(r);
                stack.push(g);
                stack.push(b);
                if let Some(a) = alpha.as_deref() {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::Hsl { h, s, l, alpha, .. }) => {
                stack.push(h);
                stack.push(s);
                stack.push(l);
                if let Some(a) = alpha.as_deref() {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
                stack.push(l);
                stack.push(c);
                stack.push(h);
                if let Some(a) = alpha.as_deref() {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
                stack.push(&left.color);
                stack.push(&right.color);
            }
            CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
                stack.extend(args.iter());
            }
            CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                stack.push(inner);
            }
            _ => {}
        }
    }
    false
}

/// 折叠颜色 AST 中的全部 `light-dark(a, b)` 为生效配色方案分支（同时校验双分支合法），
/// 使 `color-mix(in srgb, light-dark(white, black) 50%, currentColor)` 在保留 `currentcolor`
/// 的同时于声明元素处锁定 `light-dark()` 结果。
pub(crate) fn collapse_light_dark_ast(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<CssValue> {
    collapse_light_dark_ast_depth(val, color_ctx, 0)
}

fn collapse_light_dark_ast_depth(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<CssValue> {
    if depth > 128 {
        return None;
    }
    match val {
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("light-dark") => {
            let pair: Vec<&CssValue> = match args.as_slice() {
                [
                    CssValue::List {
                        separator: ListSeparator::Comma,
                        items,
                    },
                ] => items.iter().collect(),
                other => other.iter().collect(),
            };
            if pair.len() != 2 {
                return None;
            }
            eval_css_color(pair[0], color_ctx)?;
            eval_css_color(pair[1], color_ctx)?;
            let chosen = match color_ctx.used_color_scheme {
                ColorSchemePref::Light => pair[0],
                ColorSchemePref::Dark => pair[1],
            };
            collapse_light_dark_ast_depth(chosen, color_ctx, depth + 1)
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => Some(CssValue::Color(CssColor::ColorMix {
            space: *space,
            hue_method: *hue_method,
            left: Box::new(ColorMixStop {
                color: collapse_light_dark_ast_depth(&left.color, color_ctx, depth + 1)?,
                percentage: left.percentage.clone(),
            }),
            right: Box::new(ColorMixStop {
                color: collapse_light_dark_ast_depth(&right.color, color_ctx, depth + 1)?,
                percentage: right.percentage.clone(),
            }),
        })),
        CssValue::Function { name, args } => {
            let mut next = Vec::with_capacity(args.len());
            for a in args {
                next.push(collapse_light_dark_ast_depth(a, color_ctx, depth + 1)?);
            }
            Some(CssValue::Function {
                name: name.clone(),
                args: next,
            })
        }
        CssValue::List { separator, items } => {
            let mut next = Vec::with_capacity(items.len());
            for item in items {
                next.push(collapse_light_dark_ast_depth(item, color_ctx, depth + 1)?);
            }
            Some(CssValue::List {
                separator: *separator,
                items: next,
            })
        }
        CssValue::ParenBlock(inner) => Some(CssValue::ParenBlock(Box::new(
            collapse_light_dark_ast_depth(inner, color_ctx, depth + 1)?,
        ))),
        CssValue::BracketBlock(inner) => Some(CssValue::BracketBlock(Box::new(
            collapse_light_dark_ast_depth(inner, color_ctx, depth + 1)?,
        ))),
        other => Some(other.clone()),
    }
}

/// 将已折叠 `light-dark()` 的颜色 AST 格式化为保留 `currentcolor` 符号引用的规范 CSS 串。
pub(crate) fn format_color_preserving_current_color(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    format_color_preserving_current_color_depth(val, color_ctx, 0)
}

fn format_color_preserving_current_color_depth(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<String> {
    if depth > 128 {
        return None;
    }
    if !css_value_contains_current_color(val) {
        return Some(eval_css_color(val, color_ctx)?.to_css_string());
    }
    match val {
        CssValue::Color(CssColor::CurrentColor(_)) => Some("currentcolor".to_owned()),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("currentcolor") => {
            Some("currentcolor".to_owned())
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => {
            let space_name = color_space_css_name(*space);
            let hue_suffix = match hue_method {
                None | Some(HueInterpolationMethod::Shorter) => "",
                Some(HueInterpolationMethod::Longer) => " longer hue",
                Some(HueInterpolationMethod::Increasing) => " increasing hue",
                Some(HueInterpolationMethod::Decreasing) => " decreasing hue",
            };
            let eval_clamped_pct = |pct: &CssValue| -> Option<f64> {
                let p = match eval_css_qty(pct, &color_ctx.calc)? {
                    EvalQty::Percent(v) => v,
                    _ => return None,
                };
                if p.is_nan() || p <= 0.0 {
                    Some(0.0)
                } else if p >= 100.0 {
                    Some(100.0)
                } else {
                    Some(p)
                }
            };
            let l_color =
                format_color_preserving_current_color_depth(&left.color, color_ctx, depth + 1)?;
            let r_color =
                format_color_preserving_current_color_depth(&right.color, color_ctx, depth + 1)?;
            let p1 = match left.percentage.as_ref() {
                Some(pct) => Some(eval_clamped_pct(pct)?),
                None => None,
            };
            let p2 = match right.percentage.as_ref() {
                Some(pct) => Some(eval_clamped_pct(pct)?),
                None => None,
            };
            let norm_pcts: Option<(f64, f64)> = match (p1, p2) {
                (None, None) => None,
                (Some(a), None) => Some((a, (100.0 - a).clamp(0.0, 100.0))),
                (None, Some(b)) => Some(((100.0 - b).clamp(0.0, 100.0), b)),
                (Some(a), Some(b)) => {
                    let sum = a + b;
                    if sum > 100.0 {
                        Some((a * 100.0 / sum, b * 100.0 / sum))
                    } else {
                        Some((a, b))
                    }
                }
            };
            let (l_str, r_str) = match norm_pcts {
                Some((a, b)) if (a - 50.0).abs() < 1e-9 && (b - 50.0).abs() < 1e-9 => {
                    (l_color, r_color)
                }
                Some((a, b)) => (
                    format!("{l_color} {}%", format_css_number(a)),
                    format!("{r_color} {}%", format_css_number(b)),
                ),
                None => (l_color, r_color),
            };
            Some(format!(
                "color-mix(in {space_name}{hue_suffix}, {l_str}, {r_str})"
            ))
        }
        CssValue::Function { name, args } if args.len() == 1 => {
            let lower = name.to_ascii_lowercase();
            let is_rel_fn = matches!(
                lower.as_str(),
                "rgb"
                    | "rgba"
                    | "hsl"
                    | "hsla"
                    | "hwb"
                    | "lab"
                    | "lch"
                    | "oklab"
                    | "oklch"
                    | "color"
            );
            let flat = flatten_space_values(args);
            if is_rel_fn
                && flat.len() >= 2
                && matches!(flat[0], CssValue::Ident(s) if s.eq_ignore_ascii_case("from"))
            {
                let canon_fn = match lower.as_str() {
                    "rgba" => "rgb",
                    "hsla" => "hsl",
                    other => other,
                };
                let origin =
                    format_color_preserving_current_color_depth(flat[1], color_ctx, depth + 1)?;
                let mut rest = Vec::with_capacity(flat.len().saturating_sub(2));
                for (idx, item) in flat[2..].iter().enumerate() {
                    if idx == 0
                        && canon_fn == "color"
                        && let CssValue::Ident(sp) = item
                    {
                        let sp_lower = sp.to_ascii_lowercase();
                        let canon_sp = if sp_lower == "xyz" {
                            "xyz-d65".to_owned()
                        } else {
                            sp_lower
                        };
                        rest.push(canon_sp);
                    } else {
                        rest.push(format_rel_channel_locking_lengths(item, &color_ctx.calc));
                    }
                }
                return Some(format!("{canon_fn}(from {origin} {})", rest.join(" ")));
            }
            Some(serialize_css_value_raw(val))
        }
        _ => Some(serialize_css_value_raw(val)),
    }
}

fn flatten_space_values(vals: &[CssValue]) -> Vec<&CssValue> {
    let mut out = Vec::new();
    for v in vals {
        match v {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => out.extend(flatten_space_values(items)),
            other => out.push(other),
        }
    }
    out
}

fn format_exact_f64_for_calc(n: f64) -> String {
    if !n.is_finite() {
        format_calc_number(n)
    } else if n == 0.0 {
        "0".to_owned()
    } else {
        format!("{n}")
    }
}

fn format_unit_suffix(unit: &Unit) -> &str {
    match unit {
        Unit::Px => "px",
        Unit::Pt => "pt",
        Unit::Rem => "rem",
        Unit::Em => "em",
        Unit::Vw => "vw",
        Unit::Vh => "vh",
        Unit::Dvw => "dvw",
        Unit::Dvh => "dvh",
        Unit::Svw => "svw",
        Unit::Svh => "svh",
        Unit::Lvw => "lvw",
        Unit::Lvh => "lvh",
        Unit::Ch => "ch",
        Unit::Ex => "ex",
        Unit::Cap => "cap",
        Unit::Ic => "ic",
        Unit::Lh => "lh",
        Unit::Rlh => "rlh",
        Unit::Cqw => "cqw",
        Unit::Cqh => "cqh",
        Unit::Cqi => "cqi",
        Unit::Cqb => "cqb",
        Unit::Cqmin => "cqmin",
        Unit::Cqmax => "cqmax",
        Unit::Fr => "fr",
        Unit::Deg => "deg",
        Unit::Rad => "rad",
        Unit::Grad => "grad",
        Unit::Turn => "turn",
        Unit::Ms => "ms",
        Unit::S => "s",
        Unit::Other(s) => s.as_str(),
    }
}

fn format_dim_locking_lengths(
    value: f64,
    unit: &Unit,
    calc: &CalcContext,
    in_calc: bool,
) -> String {
    if let Some(EvalQty::Px(px)) = eval_css_qty(
        &CssValue::Dimension {
            value,
            unit: unit.clone(),
        },
        calc,
    ) {
        return if px.is_finite() {
            format!("{}px", format_exact_f64_for_calc(px))
        } else if in_calc {
            format!("({} * 1px)", format_calc_number(px))
        } else {
            format!("calc({} * 1px)", format_calc_number(px))
        };
    }
    let suffix = format_unit_suffix(unit);
    if value.is_finite() {
        format!("{}{suffix}", format_exact_f64_for_calc(value))
    } else if in_calc {
        format!("({} * 1{suffix})", format_calc_number(value))
    } else {
        format!("calc({} * 1{suffix})", format_calc_number(value))
    }
}

fn format_rel_channel_locking_lengths(root: &CssValue, calc: &CalcContext) -> String {
    enum Item<'a> {
        Val(&'a CssValue),
        Calc(&'a CalcExpr),
        Lit(&'static str),
        Lower(&'a str),
    }
    let mut out = String::new();
    let mut stack = vec![Item::Val(root)];
    while let Some(item) = stack.pop() {
        match item {
            Item::Lit(s) => out.push_str(s),
            Item::Lower(s) => out.push_str(&s.to_ascii_lowercase()),
            Item::Val(v) => match v {
                CssValue::List { separator, items } => {
                    let sep = match separator {
                        ListSeparator::Space => " ",
                        ListSeparator::Comma => ", ",
                    };
                    for (idx, child) in items.iter().enumerate().rev() {
                        stack.push(Item::Val(child));
                        if idx > 0 {
                            stack.push(Item::Lit(sep));
                        }
                    }
                }
                CssValue::Dimension { value, unit } => {
                    out.push_str(&format_dim_locking_lengths(*value, unit, calc, false));
                }
                CssValue::Calc(expr) => {
                    out.push_str("calc(");
                    stack.push(Item::Lit(")"));
                    stack.push(Item::Calc(expr));
                }
                CssValue::ParenBlock(inner) => {
                    out.push('(');
                    stack.push(Item::Lit(")"));
                    stack.push(Item::Val(inner));
                }
                CssValue::Function { name, args } => {
                    out.push_str(&name.to_ascii_lowercase());
                    out.push('(');
                    stack.push(Item::Lit(")"));
                    for (idx, a) in args.iter().enumerate().rev() {
                        stack.push(Item::Val(a));
                        if idx > 0 {
                            stack.push(Item::Lit(", "));
                        }
                    }
                }
                CssValue::Delim(ch) => out.push(*ch),
                CssValue::Ident(s) => out.push_str(&s.to_ascii_lowercase()),
                CssValue::Number(n) => out.push_str(&format_exact_f64_for_calc(*n)),
                CssValue::Percentage(p) => {
                    if p.is_finite() {
                        out.push_str(&format_exact_f64_for_calc(*p));
                        out.push('%');
                    } else {
                        out.push_str("calc(");
                        out.push_str(&format_calc_number(*p));
                        out.push_str(" * 1%)");
                    }
                }
                other => out.push_str(&serialize_css_value_raw(other)),
            },
            Item::Calc(expr) => match expr {
                CalcExpr::Number(n) => out.push_str(&format_exact_f64_for_calc(*n)),
                CalcExpr::Const(c) => out.push_str(&format_exact_f64_for_calc(c.value())),
                CalcExpr::Percentage(p) => {
                    if p.is_finite() {
                        out.push_str(&format_exact_f64_for_calc(*p));
                        out.push('%');
                    } else {
                        out.push('(');
                        out.push_str(&format_calc_number(*p));
                        out.push_str(" * 1%)");
                    }
                }
                CalcExpr::Dimension { value, unit } => {
                    out.push_str(&format_dim_locking_lengths(*value, unit, calc, true));
                }
                CalcExpr::Neg(inner) => {
                    out.push_str("(-1 * (");
                    stack.push(Item::Lit("))"));
                    stack.push(Item::Calc(inner));
                }
                CalcExpr::Add(a, b)
                | CalcExpr::Sub(a, b)
                | CalcExpr::Mul(a, b)
                | CalcExpr::Div(a, b) => {
                    let op = match expr {
                        CalcExpr::Add(_, _) => " + ",
                        CalcExpr::Sub(_, _) => " - ",
                        CalcExpr::Mul(_, _) => " * ",
                        _ => " / ",
                    };
                    out.push('(');
                    stack.push(Item::Lit(")"));
                    stack.push(Item::Calc(b));
                    stack.push(Item::Lit(op));
                    stack.push(Item::Calc(a));
                }
                CalcExpr::Min(items) | CalcExpr::Max(items) => {
                    out.push_str(if matches!(expr, CalcExpr::Min(_)) {
                        "min("
                    } else {
                        "max("
                    });
                    stack.push(Item::Lit(")"));
                    for (idx, child) in items.iter().enumerate().rev() {
                        stack.push(Item::Calc(child));
                        if idx > 0 {
                            stack.push(Item::Lit(", "));
                        }
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    out.push_str("clamp(");
                    stack.push(Item::Lit(")"));
                    stack.push(Item::Calc(c));
                    stack.push(Item::Lit(", "));
                    stack.push(Item::Calc(b));
                    stack.push(Item::Lit(", "));
                    stack.push(Item::Calc(a));
                }
                CalcExpr::MathFn { name, args } => {
                    out.push_str(&name.to_ascii_lowercase());
                    out.push('(');
                    stack.push(Item::Lit(")"));
                    for (idx, arg) in args.iter().enumerate().rev() {
                        match arg {
                            CalcMathArg::Expr(e) => stack.push(Item::Calc(e)),
                            CalcMathArg::Keyword(k) => stack.push(Item::Lower(k)),
                        }
                        if idx > 0 {
                            stack.push(Item::Lit(", "));
                        }
                    }
                }
                CalcExpr::SizeKeyword => out.push_str("size"),
                CalcExpr::Var { .. } => {}
            },
        }
    }
    out
}

fn compile_rel_channel(
    val: &CssValue,
    names: [&str; 3],
    pct_ref: f64,
    as_angle: bool,
    color_ctx: &ColorEvalCtx,
) -> Option<CompiledRelChannel> {
    if matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(CompiledRelChannel::None);
    }
    if let CssValue::Ident(id) = val {
        return Some(CompiledRelChannel::Slot(lookup_rel_channel_slot(
            id, names,
        )?));
    }
    if let CssValue::Function { name, args } = val
        && is_css_math_fn(name)
    {
        let expr = parse_rel_math_ast(name, args, names, 0)?.freeze_lengths(&color_ctx.calc);
        return Some(CompiledRelChannel::Math {
            expr,
            pct_ref: MathF64::from_f64(pct_ref),
            as_angle,
        });
    }
    match eval_rel_channel_static(val, pct_ref, as_angle, color_ctx)? {
        Some(v) => Some(CompiledRelChannel::Literal(MathF64::from_f64(v))),
        None => Some(CompiledRelChannel::None),
    }
}

fn compile_color_node(val: &CssValue, color_ctx: &ColorEvalCtx) -> Option<CompiledColorNode> {
    compile_color_node_depth(val, color_ctx, 0)
}

fn compile_color_node_depth(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
    depth: usize,
) -> Option<CompiledColorNode> {
    if depth > 128 {
        return None;
    }
    if !css_value_contains_current_color(val) {
        return Some(CompiledColorNode::Literal(
            eval_css_color(val, color_ctx)?.to_exact(),
        ));
    }
    match val {
        CssValue::Color(CssColor::CurrentColor(_)) => Some(CompiledColorNode::CurrentColor),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("currentcolor") => {
            Some(CompiledColorNode::CurrentColor)
        }
        CssValue::Color(CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        }) => {
            let left_pct = match left.percentage.as_ref() {
                None => None,
                Some(p) => Some(MathF64::from_f64(eval_mix_percentage(p, color_ctx)?)),
            };
            let right_pct = match right.percentage.as_ref() {
                None => None,
                Some(p) => Some(MathF64::from_f64(eval_mix_percentage(p, color_ctx)?)),
            };
            Some(CompiledColorNode::ColorMix {
                space: *space,
                hue_method: *hue_method,
                left: Box::new(compile_color_node_depth(&left.color, color_ctx, depth + 1)?),
                left_pct,
                right: Box::new(compile_color_node_depth(
                    &right.color,
                    color_ctx,
                    depth + 1,
                )?),
                right_pct,
            })
        }
        CssValue::Function { name, args } if args.len() == 1 => {
            let flat = flatten_space_values(args);
            if !matches!(flat.first(), Some(CssValue::Ident(s)) if s.eq_ignore_ascii_case("from")) {
                return None;
            }
            let fn_lower = name.to_ascii_lowercase();
            let (kind, ch_start) = parse_relative_color_kind(&fn_lower, &flat[1..])?;
            let spec = rel_space_spec(kind);
            let (ch, alpha_val) = split_slash_alpha(&flat[1 + ch_start..])?;
            if ch.len() != 3 {
                return None;
            }
            let origin = compile_color_node_depth(flat[1], color_ctx, depth + 1)?;
            let channels = [
                compile_rel_channel(
                    ch[0],
                    spec.names,
                    spec.pct_refs[0],
                    spec.as_angle[0],
                    color_ctx,
                )?,
                compile_rel_channel(
                    ch[1],
                    spec.names,
                    spec.pct_refs[1],
                    spec.as_angle[1],
                    color_ctx,
                )?,
                compile_rel_channel(
                    ch[2],
                    spec.names,
                    spec.pct_refs[2],
                    spec.as_angle[2],
                    color_ctx,
                )?,
            ];
            let alpha = match alpha_val {
                None => None,
                Some(v) => Some(compile_rel_channel(v, spec.names, 1.0, false, color_ctx)?),
            };
            Some(CompiledColorNode::Relative {
                kind,
                origin: Box::new(origin),
                channels,
                alpha,
            })
        }
        _ => None,
    }
}

/// 为单个 `<color>` 表达式构造预编译 `currentColor` 模板（冻结 `light-dark()`、系统色与相对长度）。
///
/// 不依赖 `currentColor` 时返回 `None`（热路径零堆分配）。
pub(crate) fn compile_current_color_template(
    val: &CssValue,
    color_ctx: &ColorEvalCtx,
) -> Option<CurrentColorTemplate> {
    if !css_value_contains_current_color(val) {
        return None;
    }
    let collapsed = collapse_light_dark_ast(val, color_ctx)?;
    if !css_value_contains_current_color(&collapsed) {
        return None;
    }
    if matches!(collapsed, CssValue::Color(CssColor::CurrentColor(_)))
        || matches!(&collapsed, CssValue::Ident(s) if s.eq_ignore_ascii_case("currentcolor"))
    {
        return Some(CurrentColorTemplate::CompiledColor(
            CompiledCurrentColorExpr::direct_current_color(),
        ));
    }
    let css_text = format_color_preserving_current_color(&collapsed, color_ctx)?;
    let node = compile_color_node(&collapsed, color_ctx)?;
    Some(CurrentColorTemplate::CompiledColor(
        CompiledCurrentColorExpr {
            css_text: Arc::from(css_text),
            node: Arc::new(node),
        },
    ))
}
