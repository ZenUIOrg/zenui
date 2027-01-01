//! 纯静态模式 AST 级 `var()` / `attr()` 求值器、活跃依赖提取器与 `attr()` 污点拦截。
//!
//! 从 [`super::resolve_var_static`] 拆出以保持模块精炼（单文件 <= 1,500 行）；
//! 全程零 `zenui-css-value-parse` 调用，共享于自定义属性、标准属性与关键帧替换路径。

use std::collections::BTreeSet;

use zenui_css_ir::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, ListSeparator, Unit,
};

use super::facts::Facts;
use super::property::CustomPropId;
use super::property_syntax::matches_public_syntax_runtime;
use super::resolve::{MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::sheet::PropertySyntax;
use super::shorthand::serialize_css_value_raw;
use super::static_value_parse::parse_static_css_value;
use super::value_helpers::escape_css_string_literal;

/// 单次静态 AST 代换允许产出的最大节点数，阻断恶意二元 DAG 放大。
pub(super) const MAX_STATIC_AST_NODES: usize = 4_096;

pub(super) enum StaticVarLookup {
    Valid {
        val: CssValue,
        raw: Option<String>,
        tainted: bool,
    },
    GuaranteedInvalid,
    Missing(String),
}

pub(super) enum SubstOutcome<T> {
    Value {
        val: T,
        raw: Option<String>,
        tainted: bool,
    },
    Invalid,
    Missing(String),
    CycleAttr(String),
}

/// 静态模式 AST 级 `var()` / `attr()` 代换上下文。
pub(super) struct StaticSubstCtx<'a, F> {
    pub(super) facts: &'a Facts,
    pub(super) full_cascade: bool,
    pub(super) for_standard: bool,
    pub(super) remaining_steps: usize,
    pub(super) nodes: usize,
    pub(super) active_attrs: Vec<String>,
    pub(super) lookup: F,
}

impl<'a, F> StaticSubstCtx<'a, F>
where
    F: FnMut(&str) -> StaticVarLookup,
{
    pub(super) fn new(
        facts: &'a Facts,
        full_cascade: bool,
        for_standard: bool,
        remaining_steps: usize,
        lookup: F,
    ) -> Self {
        Self {
            facts,
            full_cascade,
            for_standard,
            remaining_steps,
            nodes: 0,
            active_attrs: Vec::new(),
            lookup,
        }
    }

    pub(super) fn subst_val(&mut self, val: &CssValue, depth: usize) -> SubstOutcome<CssValue> {
        if depth > MAX_VAR_DEPTH || self.remaining_steps == 0 {
            return SubstOutcome::Invalid;
        }
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > MAX_STATIC_AST_NODES {
            return SubstOutcome::Invalid;
        }
        match val {
            CssValue::Var {
                name,
                fallback,
                fallback_raw,
            } => {
                self.remaining_steps = self.remaining_steps.saturating_sub(1);
                match (self.lookup)(name) {
                    StaticVarLookup::Valid { val, raw, tainted } => {
                        SubstOutcome::Value { val, raw, tainted }
                    }
                    StaticVarLookup::Missing(missing) => {
                        if let Some(fb) = fallback.as_deref() {
                            match self.subst_val(fb, depth + 1) {
                                SubstOutcome::Value { val, raw, tainted } => {
                                    let kept_raw = raw.or_else(|| {
                                        if !super::value::css_value_contains_var(fb)
                                            && !super::value::css_value_contains_attr(fb)
                                        {
                                            fallback_raw.clone()
                                        } else {
                                            None
                                        }
                                    });
                                    SubstOutcome::Value {
                                        val,
                                        raw: kept_raw,
                                        tainted,
                                    }
                                }
                                other => other,
                            }
                        } else {
                            SubstOutcome::Missing(missing)
                        }
                    }
                    StaticVarLookup::GuaranteedInvalid => {
                        if let Some(fb) = fallback.as_deref() {
                            match self.subst_val(fb, depth + 1) {
                                SubstOutcome::Value { val, raw, tainted } => {
                                    let kept_raw = raw.or_else(|| {
                                        if !super::value::css_value_contains_var(fb)
                                            && !super::value::css_value_contains_attr(fb)
                                        {
                                            fallback_raw.clone()
                                        } else {
                                            None
                                        }
                                    });
                                    SubstOutcome::Value {
                                        val,
                                        raw: kept_raw,
                                        tainted,
                                    }
                                }
                                other => other,
                            }
                        } else {
                            SubstOutcome::Invalid
                        }
                    }
                }
            }
            CssValue::Function { name, args } if name.eq_ignore_ascii_case("attr") => {
                self.eval_static_attr_call(args, depth)
            }
            CssValue::Calc(expr) => match self.subst_calc(expr, depth + 1) {
                SubstOutcome::Value {
                    val: c, tainted, ..
                } => SubstOutcome::Value {
                    val: CssValue::Calc(c),
                    raw: None,
                    tainted,
                },
                SubstOutcome::Invalid => SubstOutcome::Invalid,
                SubstOutcome::Missing(m) => SubstOutcome::Missing(m),
                SubstOutcome::CycleAttr(c) => SubstOutcome::CycleAttr(c),
            },
            CssValue::List { separator, items } => {
                let mut out = Vec::with_capacity(items.len());
                let mut raw_parts: Vec<String> = Vec::with_capacity(items.len());
                let mut any_custom_raw = false;
                let mut tainted = false;
                for item in items {
                    let (sub, sub_raw, sub_tainted) = match self.subst_val(item, depth + 1) {
                        SubstOutcome::Value { val, raw, tainted } => (val, raw, tainted),
                        other => return other,
                    };
                    tainted |= sub_tainted;
                    if self.for_standard && matches!(sub, CssValue::Wide(_)) && items.len() > 1 {
                        return SubstOutcome::Invalid;
                    }
                    if push_spliced_list_item(&mut out, *separator, &sub, self.for_standard)
                        .is_none()
                    {
                        return SubstOutcome::Invalid;
                    }
                    if let Some(r) = sub_raw {
                        any_custom_raw = true;
                        if !r.is_empty() {
                            raw_parts.push(r);
                        }
                    } else if !matches!(sub, CssValue::Empty) {
                        raw_parts.push(serialize_css_value_raw(&sub));
                    }
                }
                let joined_raw = any_custom_raw.then(|| {
                    let sep = match separator {
                        ListSeparator::Space => " ",
                        ListSeparator::Comma => ", ",
                    };
                    raw_parts.join(sep)
                });
                SubstOutcome::Value {
                    val: finalize_list(*separator, out),
                    raw: joined_raw,
                    tainted,
                }
            }
            CssValue::Function { name, args } => {
                let mut out = Vec::with_capacity(args.len());
                let mut raw_args: Vec<String> = Vec::with_capacity(args.len());
                let mut any_custom_raw = false;
                let mut tainted = false;
                let mut has_tainted_url = false;
                let is_url = name.eq_ignore_ascii_case("url");
                for arg in args {
                    let (sub, sub_raw, sub_tainted) = match self.subst_val(arg, depth + 1) {
                        SubstOutcome::Value { val, raw, tainted } => (val, raw, tainted),
                        other => return other,
                    };
                    tainted |= sub_tainted;
                    if is_url && sub_tainted {
                        has_tainted_url = true;
                    }
                    if self.for_standard && matches!(sub, CssValue::Wide(_)) {
                        return SubstOutcome::Invalid;
                    }
                    push_spliced_fn_arg(&mut out, &sub);
                    if let Some(r) = sub_raw {
                        any_custom_raw = true;
                        raw_args.push(r);
                    } else {
                        raw_args.push(serialize_css_value_raw(&sub));
                    }
                }
                if self.for_standard && has_tainted_url {
                    return SubstOutcome::Invalid;
                }
                let fn_raw = any_custom_raw.then(|| format!("{}({})", name, raw_args.join(", ")));
                SubstOutcome::Value {
                    val: CssValue::Function {
                        name: name.clone(),
                        args: out,
                    },
                    raw: fn_raw,
                    tainted,
                }
            }
            CssValue::Color(c) => match self.subst_color(c, depth + 1) {
                SubstOutcome::Value {
                    val: nc, tainted, ..
                } => SubstOutcome::Value {
                    val: CssValue::Color(nc),
                    raw: None,
                    tainted,
                },
                SubstOutcome::Invalid => SubstOutcome::Invalid,
                SubstOutcome::Missing(m) => SubstOutcome::Missing(m),
                SubstOutcome::CycleAttr(c) => SubstOutcome::CycleAttr(c),
            },
            CssValue::ParenBlock(inner) => match self.subst_val(inner, depth + 1) {
                SubstOutcome::Value { val, raw, tainted } => SubstOutcome::Value {
                    val: CssValue::ParenBlock(Box::new(val)),
                    raw: raw.map(|r| format!("({r})")),
                    tainted,
                },
                other => other,
            },
            CssValue::BracketBlock(inner) => match self.subst_val(inner, depth + 1) {
                SubstOutcome::Value { val, raw, tainted } => SubstOutcome::Value {
                    val: CssValue::BracketBlock(Box::new(val)),
                    raw: raw.map(|r| format!("[{r}]")),
                    tainted,
                },
                other => other,
            },
            other => SubstOutcome::Value {
                val: other.clone(),
                raw: None,
                tainted: false,
            },
        }
    }

    fn subst_color(&mut self, color: &CssColor, depth: usize) -> SubstOutcome<CssColor> {
        let mut tainted = false;
        macro_rules! eval_v {
            ($v:expr) => {
                match self.subst_val($v, depth) {
                    SubstOutcome::Value {
                        val, tainted: t, ..
                    } => {
                        tainted |= t;
                        val
                    }
                    SubstOutcome::Invalid => return SubstOutcome::Invalid,
                    SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
                    SubstOutcome::CycleAttr(c) => return SubstOutcome::CycleAttr(c),
                }
            };
        }
        macro_rules! eval_opt_box {
            ($opt:expr) => {
                match $opt.as_deref() {
                    Some(a) => Some(Box::new(eval_v!(a))),
                    None => None,
                }
            };
        }
        let val = match color {
            CssColor::Rgb { r, g, b, alpha } => CssColor::Rgb {
                r: Box::new(eval_v!(r)),
                g: Box::new(eval_v!(g)),
                b: Box::new(eval_v!(b)),
                alpha: eval_opt_box!(alpha),
            },
            CssColor::Hsl {
                h,
                s,
                l,
                alpha,
                legacy_comma,
            } => CssColor::Hsl {
                h: Box::new(eval_v!(h)),
                s: Box::new(eval_v!(s)),
                l: Box::new(eval_v!(l)),
                alpha: eval_opt_box!(alpha),
                legacy_comma: *legacy_comma,
            },
            CssColor::Oklch { l, c, h, alpha } => CssColor::Oklch {
                l: Box::new(eval_v!(l)),
                c: Box::new(eval_v!(c)),
                h: Box::new(eval_v!(h)),
                alpha: eval_opt_box!(alpha),
            },
            CssColor::ColorMix {
                space,
                hue_method,
                left,
                right,
            } => {
                let lc = eval_v!(&left.color);
                let lp = match left.percentage.as_ref() {
                    Some(p) => Some(eval_v!(p)),
                    None => None,
                };
                let rc = eval_v!(&right.color);
                let rp = match right.percentage.as_ref() {
                    Some(p) => Some(eval_v!(p)),
                    None => None,
                };
                CssColor::ColorMix {
                    space: *space,
                    hue_method: *hue_method,
                    left: Box::new(ColorMixStop {
                        color: lc,
                        percentage: lp,
                    }),
                    right: Box::new(ColorMixStop {
                        color: rc,
                        percentage: rp,
                    }),
                }
            }
            other => other.clone(),
        };
        SubstOutcome::Value {
            val,
            raw: None,
            tainted,
        }
    }

    fn subst_calc(&mut self, expr: &CalcExpr, depth: usize) -> SubstOutcome<CalcExpr> {
        if depth > MAX_VAR_DEPTH || self.remaining_steps == 0 {
            return SubstOutcome::Invalid;
        }
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > MAX_STATIC_AST_NODES {
            return SubstOutcome::Invalid;
        }
        let mut tainted = false;
        macro_rules! eval_c {
            ($e:expr) => {
                match self.subst_calc($e, depth + 1) {
                    SubstOutcome::Value {
                        val, tainted: t, ..
                    } => {
                        tainted |= t;
                        val
                    }
                    SubstOutcome::Invalid => return SubstOutcome::Invalid,
                    SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
                    SubstOutcome::CycleAttr(c) => return SubstOutcome::CycleAttr(c),
                }
            };
        }
        let val = match expr {
            CalcExpr::Var { name, fallback, .. } => {
                self.remaining_steps = self.remaining_steps.saturating_sub(1);
                let resolved = match (self.lookup)(name) {
                    StaticVarLookup::Valid {
                        val, tainted: t, ..
                    } => {
                        tainted |= t;
                        val
                    }
                    StaticVarLookup::Missing(missing) => {
                        let Some(fb) = fallback.as_deref() else {
                            return SubstOutcome::Missing(missing);
                        };
                        match self.subst_val(fb, depth + 1) {
                            SubstOutcome::Value {
                                val, tainted: t, ..
                            } => {
                                tainted |= t;
                                val
                            }
                            SubstOutcome::Invalid => return SubstOutcome::Invalid,
                            SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
                            SubstOutcome::CycleAttr(c) => return SubstOutcome::CycleAttr(c),
                        }
                    }
                    StaticVarLookup::GuaranteedInvalid => {
                        let Some(fb) = fallback.as_deref() else {
                            return SubstOutcome::Invalid;
                        };
                        match self.subst_val(fb, depth + 1) {
                            SubstOutcome::Value {
                                val, tainted: t, ..
                            } => {
                                tainted |= t;
                                val
                            }
                            SubstOutcome::Invalid => return SubstOutcome::Invalid,
                            SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
                            SubstOutcome::CycleAttr(c) => return SubstOutcome::CycleAttr(c),
                        }
                    }
                };
                match css_value_to_calc_expr(&resolved) {
                    Some(c) => c,
                    None => return SubstOutcome::Invalid,
                }
            }
            CalcExpr::Neg(a) => CalcExpr::Neg(Box::new(eval_c!(a))),
            CalcExpr::Add(a, b) => CalcExpr::Add(Box::new(eval_c!(a)), Box::new(eval_c!(b))),
            CalcExpr::Sub(a, b) => CalcExpr::Sub(Box::new(eval_c!(a)), Box::new(eval_c!(b))),
            CalcExpr::Mul(a, b) => CalcExpr::Mul(Box::new(eval_c!(a)), Box::new(eval_c!(b))),
            CalcExpr::Div(a, b) => CalcExpr::Div(Box::new(eval_c!(a)), Box::new(eval_c!(b))),
            CalcExpr::Min(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(eval_c!(it));
                }
                CalcExpr::Min(out)
            }
            CalcExpr::Max(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(eval_c!(it));
                }
                CalcExpr::Max(out)
            }
            CalcExpr::Clamp(a, b, c) => CalcExpr::Clamp(
                Box::new(eval_c!(a)),
                Box::new(eval_c!(b)),
                Box::new(eval_c!(c)),
            ),
            CalcExpr::MathFn { name, args } => {
                let mut out = Vec::with_capacity(args.len());
                for arg in args {
                    match arg {
                        CalcMathArg::Expr(e) => out.push(CalcMathArg::Expr(eval_c!(e))),
                        CalcMathArg::Keyword(k) => out.push(CalcMathArg::Keyword(k.clone())),
                    }
                }
                CalcExpr::MathFn {
                    name: name.clone(),
                    args: out,
                }
            }
            other => other.clone(),
        };
        SubstOutcome::Value {
            val,
            raw: None,
            tainted,
        }
    }

    /// AST 级 CSS Values 5 `attr()` 求值（支持 legacy、`raw-string`、`number`、`<unit>`、`%`、
    /// `type(<syntax>)`、`type(*)`、嵌套回退、环检测与 `attr()` 污点传播）。
    fn eval_static_attr_call(&mut self, args: &[CssValue], depth: usize) -> SubstOutcome<CssValue> {
        self.remaining_steps = self.remaining_steps.saturating_sub(1);
        if args.is_empty() || args.len() > 2 {
            return SubstOutcome::Invalid;
        }
        let Some((attr_name, kind)) = parse_static_attr_header_ast(&args[0]) else {
            return SubstOutcome::Invalid;
        };
        let fallback = args.get(1);
        if self.active_attrs.iter().any(|a| a == attr_name) {
            return SubstOutcome::CycleAttr(attr_name.to_owned());
        }
        let present = self.facts.subject().and_then(|n| n.attr(attr_name));
        let eval_fb = |this: &mut Self, fb: Option<&CssValue>| -> SubstOutcome<CssValue> {
            let Some(fb_val) = fb else {
                return SubstOutcome::Invalid;
            };
            if matches!(fb_val, CssValue::Empty) {
                return SubstOutcome::Value {
                    val: CssValue::Empty,
                    raw: Some(String::new()),
                    tainted: false,
                };
            }
            this.active_attrs.push(attr_name.to_owned());
            let res = this.subst_val(fb_val, depth + 1);
            this.active_attrs.pop();
            match res {
                SubstOutcome::Value { val, raw, tainted } => {
                    let non_empty = !matches!(val, CssValue::Empty);
                    SubstOutcome::Value {
                        val,
                        raw,
                        tainted: tainted || non_empty,
                    }
                }
                SubstOutcome::CycleAttr(entry) if entry == attr_name => SubstOutcome::Invalid,
                other => other,
            }
        };

        match kind {
            StaticAttrKind::Legacy => {
                if let Some(attr_val) = present.as_deref() {
                    if attr_val.len() > MAX_VAR_EXPANDED_BYTES {
                        return SubstOutcome::Invalid;
                    }
                    return SubstOutcome::Value {
                        val: CssValue::String(attr_val.to_owned()),
                        raw: Some(escape_css_string_literal(attr_val)),
                        tainted: true,
                    };
                }
                match fallback {
                    Some(fb) => eval_fb(self, Some(fb)),
                    None => SubstOutcome::Value {
                        val: CssValue::String(String::new()),
                        raw: Some("\"\"".to_owned()),
                        tainted: true,
                    },
                }
            }
            StaticAttrKind::RawString => {
                if let Some(attr_val) = present.as_deref() {
                    if attr_val.len() > MAX_VAR_EXPANDED_BYTES {
                        return SubstOutcome::Invalid;
                    }
                    return SubstOutcome::Value {
                        val: CssValue::String(attr_val.to_owned()),
                        raw: Some(escape_css_string_literal(attr_val)),
                        tainted: true,
                    };
                }
                eval_fb(self, fallback)
            }
            StaticAttrKind::Number => {
                if let Some(attr_val) = present.as_deref()
                    && let Some(n) = parse_first_attr_number_static(attr_val)
                {
                    return SubstOutcome::Value {
                        val: CssValue::Number(n),
                        raw: None,
                        tainted: true,
                    };
                }
                eval_fb(self, fallback)
            }
            StaticAttrKind::Percent => {
                if let Some(attr_val) = present.as_deref()
                    && let Some(n) = parse_first_attr_number_static(attr_val)
                {
                    return SubstOutcome::Value {
                        val: CssValue::Percentage(n),
                        raw: None,
                        tainted: true,
                    };
                }
                eval_fb(self, fallback)
            }
            StaticAttrKind::Unit(unit) => {
                if let Some(attr_val) = present.as_deref()
                    && let Some(n) = parse_first_attr_number_static(attr_val)
                {
                    return SubstOutcome::Value {
                        val: CssValue::Dimension { value: n, unit },
                        raw: None,
                        tainted: true,
                    };
                }
                eval_fb(self, fallback)
            }
            StaticAttrKind::TypeSyntax(syntax_opt) => {
                let Some(attr_val) = present.as_deref() else {
                    return eval_fb(self, fallback);
                };
                if attr_val.len() > MAX_VAR_EXPANDED_BYTES {
                    return SubstOutcome::Invalid;
                }
                let Some(parsed) = parse_static_css_value(attr_val) else {
                    return eval_fb(self, fallback);
                };
                if matches!(parsed, CssValue::Wide(_)) {
                    return eval_fb(self, fallback);
                }
                self.active_attrs.push(attr_name.to_owned());
                let inner_res = self.subst_val(&parsed, depth + 1);
                self.active_attrs.pop();
                let (sub_val, sub_raw) = match inner_res {
                    SubstOutcome::Value { val, raw, .. } => (val, raw),
                    SubstOutcome::CycleAttr(entry) if entry == attr_name => {
                        return eval_fb(self, fallback);
                    }
                    SubstOutcome::CycleAttr(entry) => return SubstOutcome::CycleAttr(entry),
                    SubstOutcome::Invalid | SubstOutcome::Missing(_) => {
                        return eval_fb(self, fallback);
                    }
                };
                if matches!(sub_val, CssValue::Wide(_)) {
                    return eval_fb(self, fallback);
                }
                let check_raw = sub_raw
                    .clone()
                    .unwrap_or_else(|| serialize_css_value_raw(&sub_val));
                if let Some(ref syn) = syntax_opt
                    && !matches_public_syntax_runtime(syn, &sub_val, &check_raw, self.full_cascade)
                {
                    return eval_fb(self, fallback);
                }
                SubstOutcome::Value {
                    val: sub_val,
                    raw: Some(check_raw),
                    tainted: true,
                }
            }
            StaticAttrKind::UnknownUnit => eval_fb(self, fallback),
        }
    }
}

enum StaticAttrKind {
    Legacy,
    RawString,
    Number,
    Percent,
    Unit(Unit),
    TypeSyntax(Option<PropertySyntax>),
    UnknownUnit,
}

fn parse_static_attr_header_ast(header: &CssValue) -> Option<(&str, StaticAttrKind)> {
    let items: &[CssValue] = match header {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let attr_name = match items.first()? {
        CssValue::Ident(s) if !s.is_empty() => s.as_str(),
        _ => return None,
    };
    if items.len() == 1 {
        return Some((attr_name, StaticAttrKind::Legacy));
    }
    if items.len() != 2 {
        return None;
    }
    let kind = match &items[1] {
        CssValue::Delim('%') => StaticAttrKind::Percent,
        CssValue::Ident(ty) => {
            let lower = ty.to_ascii_lowercase();
            if lower == "raw-string" {
                StaticAttrKind::RawString
            } else if lower == "number" {
                StaticAttrKind::Number
            } else if is_known_attr_unit_static(&lower) {
                StaticAttrKind::Unit(Unit::from_css(&lower))
            } else {
                StaticAttrKind::UnknownUnit
            }
        }
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("type") => {
            let syntax_opt = parse_attr_type_syntax_ast(args)?;
            StaticAttrKind::TypeSyntax(syntax_opt)
        }
        _ => return None,
    };
    Some((attr_name, kind))
}

fn is_known_attr_unit_static(lower: &str) -> bool {
    matches!(
        lower,
        "px" | "em"
            | "rem"
            | "ex"
            | "rex"
            | "cap"
            | "rcap"
            | "ch"
            | "rch"
            | "ic"
            | "ric"
            | "lh"
            | "rlh"
            | "vw"
            | "vh"
            | "vi"
            | "vb"
            | "vmin"
            | "vmax"
            | "svw"
            | "svh"
            | "svi"
            | "svb"
            | "svmin"
            | "svmax"
            | "lvw"
            | "lvh"
            | "lvi"
            | "lvb"
            | "lvmin"
            | "lvmax"
            | "dvw"
            | "dvh"
            | "dvi"
            | "dvb"
            | "dvmin"
            | "dvmax"
            | "cqw"
            | "cqh"
            | "cqi"
            | "cqb"
            | "cqmin"
            | "cqmax"
            | "cm"
            | "mm"
            | "q"
            | "in"
            | "pt"
            | "pc"
            | "deg"
            | "rad"
            | "grad"
            | "turn"
            | "s"
            | "ms"
            | "hz"
            | "khz"
            | "dpi"
            | "dpcm"
            | "dppx"
            | "x"
            | "fr"
    )
}

/// 从 `attr(... type(<syntax>))` 的 AST 参数直接解析允许的语法（拒绝 `<url>`，`type(*)` 返回 `Some(None)`）。
fn parse_attr_type_syntax_ast(args: &[CssValue]) -> Option<Option<PropertySyntax>> {
    let [arg] = args else {
        return None;
    };
    let items: &[CssValue] = match arg {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if matches!(items, [CssValue::Delim('*')]) {
        return Some(None);
    }
    let mut branches = Vec::new();
    for part in items.split(|v| matches!(v, CssValue::Delim('|'))) {
        if part.is_empty() {
            return None;
        }
        let (core, mult) = match part.last() {
            Some(CssValue::Delim('+')) => (&part[..part.len() - 1], Some('+')),
            Some(CssValue::Delim('#')) => (&part[..part.len() - 1], Some('#')),
            _ => (part, None),
        };
        let atom = match core {
            [
                CssValue::Delim('<'),
                CssValue::Ident(name),
                CssValue::Delim('>'),
            ] => {
                match name.as_str() {
                    "length" => PropertySyntax::Length,
                    "percentage" => PropertySyntax::Percentage,
                    "length-percentage" => PropertySyntax::LengthPercentage,
                    "color" => PropertySyntax::Color,
                    "number" => PropertySyntax::Number,
                    "integer" => PropertySyntax::Integer,
                    "angle" => PropertySyntax::Angle,
                    "time" => PropertySyntax::Time,
                    "resolution" => PropertySyntax::Resolution,
                    "custom-ident" => PropertySyntax::CustomIdent,
                    "string" => PropertySyntax::StringVal,
                    "image" => PropertySyntax::Image,
                    "transform-function" => PropertySyntax::TransformFunction,
                    "transform-list" => {
                        if mult.is_some() {
                            return None;
                        }
                        PropertySyntax::TransformList
                    }
                    // CSS Values 5 `attr(... type(...))` 禁止 `<url>`。
                    _ => return None,
                }
            }
            [CssValue::Ident(other)] => {
                if [
                    "initial",
                    "inherit",
                    "unset",
                    "revert",
                    "revert-layer",
                    "default",
                ]
                .iter()
                .any(|kw| other.eq_ignore_ascii_case(kw))
                {
                    return None;
                }
                PropertySyntax::Ident(other.clone())
            }
            _ => return None,
        };
        branches.push(match mult {
            Some(ch) => PropertySyntax::Multiplier(Box::new(atom), ch),
            None => atom,
        });
    }
    if branches.is_empty() {
        return None;
    }
    let syn = if branches.len() == 1 {
        branches.pop().expect("len 1")
    } else {
        PropertySyntax::Union(branches)
    };
    Some(Some(syn))
}

/// 按 CSS Values 5 规则从 HTML 属性原文消费首个 `<number-token>`（仅跳过前导 `/*…*/`，拒绝前导空白或带单位后缀）。
fn parse_first_attr_number_static(input: &str) -> Option<f64> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
        i += 2;
        let mut closed = false;
        while i + 1 < bytes.len() {
            if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                i += 2;
                closed = true;
                break;
            }
            i += 1;
        }
        if !closed {
            return None;
        }
    }
    if i >= bytes.len() {
        return None;
    }
    let start = i;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let mut has_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
    }
    if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digit = true;
            i += 1;
        }
    }
    if !has_digit {
        return None;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    // 紧跟 `%` 或标识符起点的记号为 `<percentage>` / `<dimension>`，拒绝。
    if i < bytes.len()
        && (bytes[i] == b'%'
            || bytes[i].is_ascii_alphabetic()
            || bytes[i] == b'_'
            || bytes[i] >= 0x80
            || (bytes[i] == b'-'
                && i + 1 < bytes.len()
                && (bytes[i + 1].is_ascii_alphabetic()
                    || bytes[i + 1] == b'_'
                    || bytes[i + 1] == b'-')))
    {
        return None;
    }
    let val: f64 = input[start..i].parse().ok()?;
    val.is_finite().then_some(val)
}

/// 迭代提取 AST 表达式中当前活跃（顶层且未被已解析变量短路）的 `Pending` 自定义属性依赖集合，
/// 供固定点拓扑归约与 Tarjan SCC 循环检测使用（严格对齐 `extract_active_pending_targets`）。
pub(super) fn collect_active_pending_var_deps(
    root: &CssValue,
    pending_set: &BTreeSet<CustomPropId>,
    is_valid_non_pending: &dyn Fn(CustomPropId) -> bool,
) -> Vec<CustomPropId> {
    enum Node<'a> {
        Val(&'a CssValue),
        Calc(&'a CalcExpr),
    }
    let mut deps = Vec::new();
    let mut stack = vec![Node::Val(root)];
    while let Some(node) = stack.pop() {
        match node {
            Node::Val(v) => match v {
                CssValue::Var { name, fallback, .. } => {
                    if let Some(cid) = CustomPropId::lookup_existing(name) {
                        if pending_set.contains(&cid) {
                            if !deps.contains(&cid) {
                                deps.push(cid);
                            }
                            continue;
                        }
                        if is_valid_non_pending(cid) {
                            // 目标已确定有效，回退分支不活跃。
                            continue;
                        }
                    }
                    if let Some(fb) = fallback.as_deref() {
                        stack.push(Node::Val(fb));
                    }
                }
                CssValue::Calc(e) => stack.push(Node::Calc(e)),
                CssValue::List { items, .. } | CssValue::Function { args: items, .. } => {
                    for it in items {
                        stack.push(Node::Val(it));
                    }
                }
                CssValue::ParenBlock(i) | CssValue::BracketBlock(i) => stack.push(Node::Val(i)),
                CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
                    stack.push(Node::Val(r));
                    stack.push(Node::Val(g));
                    stack.push(Node::Val(b));
                    if let Some(a) = alpha.as_deref() {
                        stack.push(Node::Val(a));
                    }
                }
                CssValue::Color(CssColor::Hsl { h, s, l, alpha, .. }) => {
                    stack.push(Node::Val(h));
                    stack.push(Node::Val(s));
                    stack.push(Node::Val(l));
                    if let Some(a) = alpha.as_deref() {
                        stack.push(Node::Val(a));
                    }
                }
                CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
                    stack.push(Node::Val(l));
                    stack.push(Node::Val(c));
                    stack.push(Node::Val(h));
                    if let Some(a) = alpha.as_deref() {
                        stack.push(Node::Val(a));
                    }
                }
                CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
                    stack.push(Node::Val(&left.color));
                    stack.push(Node::Val(&right.color));
                    if let Some(p) = &left.percentage {
                        stack.push(Node::Val(p));
                    }
                    if let Some(p) = &right.percentage {
                        stack.push(Node::Val(p));
                    }
                }
                _ => {}
            },
            Node::Calc(e) => match e {
                CalcExpr::Var { name, fallback, .. } => {
                    if let Some(cid) = CustomPropId::lookup_existing(name) {
                        if pending_set.contains(&cid) {
                            if !deps.contains(&cid) {
                                deps.push(cid);
                            }
                            continue;
                        }
                        if is_valid_non_pending(cid) {
                            continue;
                        }
                    }
                    if let Some(fb) = fallback.as_deref() {
                        stack.push(Node::Val(fb));
                    }
                }
                CalcExpr::Neg(a) => stack.push(Node::Calc(a)),
                CalcExpr::Add(a, b)
                | CalcExpr::Sub(a, b)
                | CalcExpr::Mul(a, b)
                | CalcExpr::Div(a, b) => {
                    stack.push(Node::Calc(a));
                    stack.push(Node::Calc(b));
                }
                CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                    for x in xs {
                        stack.push(Node::Calc(x));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    stack.push(Node::Calc(a));
                    stack.push(Node::Calc(b));
                    stack.push(Node::Calc(c));
                }
                CalcExpr::MathFn { args, .. } => {
                    for arg in args {
                        if let CalcMathArg::Expr(ex) = arg {
                            stack.push(Node::Calc(ex));
                        }
                    }
                }
                _ => {}
            },
        }
    }
    deps
}

pub(super) fn css_value_contains_url_fn(root: &CssValue) -> bool {
    let mut stack = vec![root];
    while let Some(v) = stack.pop() {
        match v {
            CssValue::Function { name, args } => {
                if name.eq_ignore_ascii_case("url") {
                    return true;
                }
                stack.extend(args.iter());
            }
            CssValue::List { items, .. } => stack.extend(items.iter()),
            CssValue::ParenBlock(i) | CssValue::BracketBlock(i) => stack.push(i),
            _ => {}
        }
    }
    false
}

fn push_spliced_list_item(
    out: &mut Vec<CssValue>,
    sep: ListSeparator,
    val: &CssValue,
    for_standard: bool,
) -> Option<()> {
    match val {
        CssValue::Empty => {
            if sep == ListSeparator::Space {
                return Some(());
            }
            if for_standard {
                return None;
            }
            Some(())
        }
        CssValue::List {
            separator: inner_sep,
            items,
        } if *inner_sep == sep => {
            for it in items {
                push_spliced_list_item(out, sep, it, for_standard)?;
            }
            Some(())
        }
        other => {
            out.push(other.clone());
            Some(())
        }
    }
}

fn push_spliced_fn_arg(out: &mut Vec<CssValue>, val: &CssValue) {
    match val {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => {
            for it in items {
                push_spliced_fn_arg(out, it);
            }
        }
        other => out.push(other.clone()),
    }
}

fn finalize_list(sep: ListSeparator, mut items: Vec<CssValue>) -> CssValue {
    match items.len() {
        0 => CssValue::Empty,
        1 => items.pop().expect("len == 1"),
        _ => CssValue::List {
            separator: sep,
            items,
        },
    }
}

fn css_value_to_calc_expr(val: &CssValue) -> Option<CalcExpr> {
    match val {
        CssValue::Number(v) => Some(CalcExpr::Number(*v)),
        CssValue::Percentage(v) => Some(CalcExpr::Percentage(*v)),
        CssValue::Dimension { value, unit } => Some(CalcExpr::Dimension {
            value: *value,
            unit: unit.clone(),
        }),
        CssValue::Calc(expr) => Some(expr.clone()),
        _ => None,
    }
}
