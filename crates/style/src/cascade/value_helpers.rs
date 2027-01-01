//! `CssValue` 替换函数检测（`var()`/`attr()`）与 `<custom-ident>` 提取辅助。

use std::borrow::Cow;
use std::fmt::Write as _;

use zenui_css_ir::value::{
    CalcConst, CalcExpr, CalcMathArg, CssColor, CssValue, CssWideKeyword, ListSeparator,
};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::lexer::{CssToken, tokenize};

use super::color_spaces::color_space_css_name;
use super::property::StandardProperty;

enum ValOrCalc<'a> {
    Val(&'a CssValue),
    ValSlice(&'a [CssValue]),
    Calc(&'a CalcExpr),
    CalcSlice(&'a [CalcExpr]),
    MathArgSlice(&'a [CalcMathArg]),
}

fn push_color_children<'a>(stack: &mut Vec<ValOrCalc<'a>>, color: &'a CssColor) {
    match color {
        CssColor::Rgb { r, g, b, alpha } => {
            stack.push(ValOrCalc::Val(r));
            stack.push(ValOrCalc::Val(g));
            stack.push(ValOrCalc::Val(b));
            if let Some(a) = alpha {
                stack.push(ValOrCalc::Val(a));
            }
        }
        CssColor::Hsl { h, s, l, alpha, .. } => {
            stack.push(ValOrCalc::Val(h));
            stack.push(ValOrCalc::Val(s));
            stack.push(ValOrCalc::Val(l));
            if let Some(a) = alpha {
                stack.push(ValOrCalc::Val(a));
            }
        }
        CssColor::Oklch { l, c, h, alpha } => {
            stack.push(ValOrCalc::Val(l));
            stack.push(ValOrCalc::Val(c));
            stack.push(ValOrCalc::Val(h));
            if let Some(a) = alpha {
                stack.push(ValOrCalc::Val(a));
            }
        }
        CssColor::ColorMix { left, right, .. } => {
            stack.push(ValOrCalc::Val(&left.color));
            if let Some(p) = &left.percentage {
                stack.push(ValOrCalc::Val(p));
            }
            stack.push(ValOrCalc::Val(&right.color));
            if let Some(p) = &right.percentage {
                stack.push(ValOrCalc::Val(p));
            }
        }
        _ => {}
    }
}

fn push_calc_children<'a>(stack: &mut Vec<ValOrCalc<'a>>, expr: &'a CalcExpr) {
    match expr {
        CalcExpr::Neg(a) => stack.push(ValOrCalc::Calc(a)),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            stack.push(ValOrCalc::Calc(a));
            stack.push(ValOrCalc::Calc(b));
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
            if !xs.is_empty() {
                stack.push(ValOrCalc::CalcSlice(xs));
            }
        }
        CalcExpr::Clamp(a, b, c) => {
            stack.push(ValOrCalc::Calc(a));
            stack.push(ValOrCalc::Calc(b));
            stack.push(ValOrCalc::Calc(c));
        }
        CalcExpr::MathFn { args, .. } if !args.is_empty() => {
            stack.push(ValOrCalc::MathArgSlice(args));
        }
        _ => {}
    }
}

/// 迭代检测解析后的 [`CssValue`] 是否包含 `var(...)` 替换调用（`O(depth)` 切片游标栈，零调用栈递归）。
pub(crate) fn css_value_contains_var(val: &CssValue) -> bool {
    let mut stack = vec![ValOrCalc::Val(val)];
    while let Some(item) = stack.pop() {
        match item {
            ValOrCalc::ValSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(ValOrCalc::ValSlice(rest));
                    }
                    stack.push(ValOrCalc::Val(first));
                }
            }
            ValOrCalc::CalcSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(ValOrCalc::CalcSlice(rest));
                    }
                    stack.push(ValOrCalc::Calc(first));
                }
            }
            ValOrCalc::MathArgSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(ValOrCalc::MathArgSlice(rest));
                    }
                    if let CalcMathArg::Expr(e) = first {
                        stack.push(ValOrCalc::Calc(e));
                    }
                }
            }
            ValOrCalc::Val(v) => match v {
                CssValue::Var { .. } => return true,
                CssValue::Calc(expr) => stack.push(ValOrCalc::Calc(expr)),
                CssValue::Color(c) => push_color_children(&mut stack, c),
                CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
                    if !args.is_empty() {
                        stack.push(ValOrCalc::ValSlice(args));
                    }
                }
                CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                    stack.push(ValOrCalc::Val(inner));
                }
                CssValue::RawTokens(raw) if has_var_in_raw(raw) => {
                    return true;
                }
                _ => {}
            },
            ValOrCalc::Calc(expr) => match expr {
                CalcExpr::Var { .. } => return true,
                other => push_calc_children(&mut stack, other),
            },
        }
    }
    false
}

/// 迭代检测解析后的 [`CssValue`] 是否包含 `attr(...)` 函数调用（`O(depth)` 切片游标栈，零调用栈递归）。
pub(crate) fn css_value_contains_attr(val: &CssValue) -> bool {
    let mut stack = vec![ValOrCalc::Val(val)];
    while let Some(item) = stack.pop() {
        match item {
            ValOrCalc::ValSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(ValOrCalc::ValSlice(rest));
                    }
                    stack.push(ValOrCalc::Val(first));
                }
            }
            ValOrCalc::CalcSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(ValOrCalc::CalcSlice(rest));
                    }
                    stack.push(ValOrCalc::Calc(first));
                }
            }
            ValOrCalc::MathArgSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(ValOrCalc::MathArgSlice(rest));
                    }
                    if let CalcMathArg::Expr(e) = first {
                        stack.push(ValOrCalc::Calc(e));
                    }
                }
            }
            ValOrCalc::Val(v) => match v {
                CssValue::Function { name, args } => {
                    if name.eq_ignore_ascii_case("attr") {
                        return true;
                    }
                    if !args.is_empty() {
                        stack.push(ValOrCalc::ValSlice(args));
                    }
                }
                CssValue::Var {
                    fallback,
                    fallback_raw,
                    ..
                } => {
                    if fallback_raw.as_deref().is_some_and(has_attr_in_raw) {
                        return true;
                    }
                    if let Some(fb) = fallback {
                        stack.push(ValOrCalc::Val(fb));
                    }
                }
                CssValue::Calc(expr) => stack.push(ValOrCalc::Calc(expr)),
                CssValue::Color(c) => push_color_children(&mut stack, c),
                CssValue::List { items, .. } => {
                    if !items.is_empty() {
                        stack.push(ValOrCalc::ValSlice(items));
                    }
                }
                CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                    stack.push(ValOrCalc::Val(inner));
                }
                CssValue::RawTokens(raw) if has_attr_in_raw(raw) => {
                    return true;
                }
                _ => {}
            },
            ValOrCalc::Calc(expr) => match expr {
                CalcExpr::Var {
                    fallback,
                    fallback_raw,
                    ..
                } => {
                    if fallback_raw.as_deref().is_some_and(has_attr_in_raw) {
                        return true;
                    }
                    if let Some(fb) = fallback {
                        stack.push(ValOrCalc::Val(fb));
                    }
                }
                other => push_calc_children(&mut stack, other),
            },
        }
    }
    false
}

/// 迭代检测值 AST 中是否包含未解析为 `CssValue::Var` 的畸形 `var(...)` 函数节点（`O(depth)` 切片游标栈）。
pub(crate) fn contains_malformed_var_fn(value: &CssValue) -> bool {
    let mut stack = vec![std::slice::from_ref(value)];
    while let Some(slice) = stack.pop() {
        let Some((v, rest)) = slice.split_first() else {
            continue;
        };
        if !rest.is_empty() {
            stack.push(rest);
        }
        match v {
            CssValue::Function { name, args } => {
                if name.eq_ignore_ascii_case("var") {
                    return true;
                }
                if !args.is_empty() {
                    stack.push(args);
                }
            }
            CssValue::List { items, .. } => {
                if !items.is_empty() {
                    stack.push(items);
                }
            }
            CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                stack.push(std::slice::from_ref(inner.as_ref()));
            }
            CssValue::Var {
                fallback: Some(fb), ..
            } => stack.push(std::slice::from_ref(fb.as_ref())),
            _ => {}
        }
    }
    false
}

enum FmtItem<'a> {
    Lit(&'static str),
    Val(&'a CssValue),
    ValSlice {
        items: &'a [CssValue],
        sep: &'static str,
        need_sep: bool,
    },
    CalcOuter(&'a CalcExpr),
    CalcInner(&'a CalcExpr),
    CalcSlice {
        items: &'a [CalcExpr],
        need_sep: bool,
    },
    MathArgSlice {
        items: &'a [CalcMathArg],
        need_sep: bool,
    },
}

fn push_color_mix_stop<'a>(
    stack: &mut Vec<FmtItem<'a>>,
    stop: &'a zenui_css_ir::value::ColorMixStop,
) {
    if let Some(p) = &stop.percentage {
        stack.push(FmtItem::Val(p));
        stack.push(FmtItem::Lit(" "));
    }
    stack.push(FmtItem::Val(&stop.color));
}

/// 严格受字节容量上限约束的字符串写入器：扩容绝不越过 `limit`，超限时置位并立即终止写入。
struct BoundedFmtBuf {
    buf: String,
    limit: usize,
    overflowed: bool,
}

impl BoundedFmtBuf {
    fn new(limit: usize) -> Self {
        Self {
            buf: String::new(),
            limit,
            overflowed: false,
        }
    }

    fn push_str(&mut self, s: &str) -> bool {
        if self.overflowed {
            return false;
        }
        let Some(new_len) = self.buf.len().checked_add(s.len()) else {
            self.overflowed = true;
            return false;
        };
        if new_len > self.limit {
            self.overflowed = true;
            return false;
        }
        if new_len > self.buf.capacity() {
            let target_cap = self
                .buf
                .capacity()
                .saturating_mul(2)
                .max(new_len)
                .min(self.limit);
            if self
                .buf
                .try_reserve_exact(target_cap.saturating_sub(self.buf.len()))
                .is_err()
            {
                self.overflowed = true;
                return false;
            }
        }
        self.buf.push_str(s);
        true
    }

    fn push(&mut self, ch: char) -> bool {
        let mut tmp = [0_u8; 4];
        self.push_str(ch.encode_utf8(&mut tmp))
    }

    fn push_escaped_ident(&mut self, ident: &str) -> bool {
        let first_is_dash = ident.starts_with('-');
        if ident == "-" {
            return self.push_str("\\-");
        }
        for (idx, ch) in ident.chars().enumerate() {
            if ch == '\0' {
                if !self.push('\u{FFFD}') {
                    return false;
                }
                continue;
            }
            if matches!(ch, '\x01'..='\x1F' | '\x7F')
                || (ch.is_ascii_digit() && (idx == 0 || (idx == 1 && first_is_dash)))
            {
                if write!(self, "\\{:x} ", ch as u32).is_err() {
                    return false;
                }
                continue;
            }
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || !ch.is_ascii() {
                if !self.push(ch) {
                    return false;
                }
            } else if !self.push('\\') || !self.push(ch) {
                return false;
            }
        }
        true
    }

    fn push_escaped_string(&mut self, s: &str) -> bool {
        if !self.push('"') {
            return false;
        }
        for ch in s.chars() {
            let ok = match ch {
                '\\' => self.push_str("\\\\"),
                '"' => self.push_str("\\\""),
                '\0' => self.push_str("\\fffd "),
                '\x01'..='\x1F' | '\x7F' => write!(self, "\\{:x} ", ch as u32).is_ok(),
                other => self.push(other),
            };
            if !ok {
                return false;
            }
        }
        self.push('"')
    }
}

impl std::fmt::Write for BoundedFmtBuf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if self.push_str(s) {
            Ok(())
        } else {
            Err(std::fmt::Error)
        }
    }
}

fn run_fmt_stack(mut stack: Vec<FmtItem<'_>>, out: &mut BoundedFmtBuf) -> bool {
    while let Some(item) = stack.pop() {
        if out.overflowed {
            return false;
        }
        match item {
            FmtItem::Lit(s) => {
                out.push_str(s);
            }
            FmtItem::ValSlice {
                items,
                sep,
                need_sep,
            } => {
                if let Some((first, rest)) = items.split_first() {
                    if need_sep {
                        out.push_str(sep);
                    }
                    if !rest.is_empty() {
                        stack.push(FmtItem::ValSlice {
                            items: rest,
                            sep,
                            need_sep: true,
                        });
                    }
                    stack.push(FmtItem::Val(first));
                }
            }
            FmtItem::CalcSlice { items, need_sep } => {
                if let Some((first, rest)) = items.split_first() {
                    if need_sep {
                        out.push_str(", ");
                    }
                    if !rest.is_empty() {
                        stack.push(FmtItem::CalcSlice {
                            items: rest,
                            need_sep: true,
                        });
                    }
                    stack.push(FmtItem::CalcInner(first));
                }
            }
            FmtItem::MathArgSlice { items, need_sep } => {
                if let Some((first, rest)) = items.split_first() {
                    if need_sep {
                        out.push_str(", ");
                    }
                    if !rest.is_empty() {
                        stack.push(FmtItem::MathArgSlice {
                            items: rest,
                            need_sep: true,
                        });
                    }
                    match first {
                        CalcMathArg::Keyword(kw) => {
                            out.push_str(kw);
                        }
                        CalcMathArg::Expr(e) => stack.push(FmtItem::CalcInner(e)),
                    }
                }
            }
            FmtItem::CalcOuter(expr) => match expr {
                CalcExpr::Min(args) => {
                    out.push_str("min(");
                    stack.push(FmtItem::Lit(")"));
                    if !args.is_empty() {
                        stack.push(FmtItem::CalcSlice {
                            items: args,
                            need_sep: false,
                        });
                    }
                }
                CalcExpr::Max(args) => {
                    out.push_str("max(");
                    stack.push(FmtItem::Lit(")"));
                    if !args.is_empty() {
                        stack.push(FmtItem::CalcSlice {
                            items: args,
                            need_sep: false,
                        });
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    out.push_str("clamp(");
                    stack.push(FmtItem::Lit(")"));
                    stack.push(FmtItem::CalcInner(c));
                    stack.push(FmtItem::Lit(", "));
                    stack.push(FmtItem::CalcInner(b));
                    stack.push(FmtItem::Lit(", "));
                    stack.push(FmtItem::CalcInner(a));
                }
                CalcExpr::MathFn { name, args } => {
                    out.push_str(name);
                    out.push('(');
                    stack.push(FmtItem::Lit(")"));
                    if !args.is_empty() {
                        stack.push(FmtItem::MathArgSlice {
                            items: args,
                            need_sep: false,
                        });
                    }
                }
                other => {
                    out.push_str("calc(");
                    stack.push(FmtItem::Lit(")"));
                    stack.push(FmtItem::CalcInner(other));
                }
            },
            FmtItem::CalcInner(expr) => match expr {
                CalcExpr::Number(n) => {
                    let _ = write!(out, "{n}");
                }
                CalcExpr::Const(c) => {
                    out.push_str(match c {
                        CalcConst::Infinity => "infinity",
                        CalcConst::NegInfinity => "-infinity",
                        CalcConst::NaN => "NaN",
                        CalcConst::Pi => "pi",
                        CalcConst::E => "e",
                    });
                }
                CalcExpr::Percentage(p) => {
                    let _ = write!(out, "{p}%");
                }
                CalcExpr::Dimension { value, unit } => {
                    let _ = write!(out, "{value}{}", unit.as_str());
                }
                CalcExpr::SizeKeyword => {
                    out.push_str("size");
                }
                CalcExpr::Var {
                    name,
                    fallback,
                    fallback_raw,
                } => {
                    out.push_str("var(");
                    out.push_str(name);
                    match (fallback_raw, fallback) {
                        (Some(raw), _) => {
                            out.push_str(", ");
                            out.push_str(raw);
                            out.push(')');
                        }
                        (None, Some(fb)) => {
                            out.push_str(", ");
                            stack.push(FmtItem::Lit(")"));
                            stack.push(FmtItem::Val(fb));
                        }
                        (None, None) => {
                            out.push(')');
                        }
                    }
                }
                CalcExpr::Neg(inner) => {
                    out.push_str("(-1 * (");
                    stack.push(FmtItem::Lit("))"));
                    stack.push(FmtItem::CalcInner(inner));
                }
                CalcExpr::Add(l, r) => {
                    out.push('(');
                    stack.push(FmtItem::Lit(")"));
                    stack.push(FmtItem::CalcInner(r));
                    stack.push(FmtItem::Lit(" + "));
                    stack.push(FmtItem::CalcInner(l));
                }
                CalcExpr::Sub(l, r) => {
                    out.push('(');
                    stack.push(FmtItem::Lit(")"));
                    stack.push(FmtItem::CalcInner(r));
                    stack.push(FmtItem::Lit(" - "));
                    stack.push(FmtItem::CalcInner(l));
                }
                CalcExpr::Mul(l, r) => {
                    out.push('(');
                    stack.push(FmtItem::Lit(")"));
                    stack.push(FmtItem::CalcInner(r));
                    stack.push(FmtItem::Lit(" * "));
                    stack.push(FmtItem::CalcInner(l));
                }
                CalcExpr::Div(l, r) => {
                    out.push('(');
                    stack.push(FmtItem::Lit(")"));
                    stack.push(FmtItem::CalcInner(r));
                    stack.push(FmtItem::Lit(" / "));
                    stack.push(FmtItem::CalcInner(l));
                }
                CalcExpr::Min(_)
                | CalcExpr::Max(_)
                | CalcExpr::Clamp(_, _, _)
                | CalcExpr::MathFn { .. } => stack.push(FmtItem::CalcOuter(expr)),
            },
            FmtItem::Val(val) => match val {
                CssValue::Empty => {}
                CssValue::Wide(kw) => {
                    out.push_str(match kw {
                        CssWideKeyword::Initial => "initial",
                        CssWideKeyword::Inherit => "inherit",
                        CssWideKeyword::Unset => "unset",
                        CssWideKeyword::Revert => "revert",
                        CssWideKeyword::RevertLayer => "revert-layer",
                    });
                }
                CssValue::Ident(s) => {
                    out.push_escaped_ident(s);
                }
                CssValue::String(s) => {
                    out.push_escaped_string(s);
                }
                CssValue::Number(n) => {
                    let _ = write!(out, "{n}");
                }
                CssValue::Percentage(p) => {
                    let _ = write!(out, "{p}%");
                }
                CssValue::Dimension { value, unit } => {
                    let _ = write!(out, "{value}{}", unit.as_str());
                }
                CssValue::Color(c) => match c {
                    CssColor::Hex([r, g, b, a]) => {
                        if *a == 255 {
                            let _ = write!(out, "rgb({r}, {g}, {b})");
                        } else {
                            let _ = write!(out, "rgba({r}, {g}, {b}, {})", f64::from(*a) / 255.0);
                        }
                    }
                    CssColor::Named { .. }
                    | CssColor::CurrentColor(_)
                    | CssColor::System { .. }
                    | CssColor::WebkitLink { .. } => {
                        if let Some(t) = c.ident_text() {
                            out.push_str(t);
                        }
                    }
                    CssColor::Rgb { r, g, b, alpha } => {
                        out.push_str("rgb(");
                        stack.push(FmtItem::Lit(")"));
                        if let Some(a) = alpha {
                            stack.push(FmtItem::Val(a));
                            stack.push(FmtItem::Lit(" / "));
                        }
                        stack.push(FmtItem::Val(b));
                        stack.push(FmtItem::Lit(" "));
                        stack.push(FmtItem::Val(g));
                        stack.push(FmtItem::Lit(" "));
                        stack.push(FmtItem::Val(r));
                    }
                    CssColor::Hsl {
                        h,
                        s,
                        l,
                        alpha,
                        legacy_comma,
                    } => {
                        if *legacy_comma {
                            out.push_str(if alpha.is_some() { "hsla(" } else { "hsl(" });
                            stack.push(FmtItem::Lit(")"));
                            if let Some(a) = alpha {
                                stack.push(FmtItem::Val(a));
                                stack.push(FmtItem::Lit(", "));
                            }
                            stack.push(FmtItem::Val(l));
                            stack.push(FmtItem::Lit(", "));
                            stack.push(FmtItem::Val(s));
                            stack.push(FmtItem::Lit(", "));
                            stack.push(FmtItem::Val(h));
                        } else {
                            out.push_str("hsl(");
                            stack.push(FmtItem::Lit(")"));
                            if let Some(a) = alpha {
                                stack.push(FmtItem::Val(a));
                                stack.push(FmtItem::Lit(" / "));
                            }
                            stack.push(FmtItem::Val(l));
                            stack.push(FmtItem::Lit(" "));
                            stack.push(FmtItem::Val(s));
                            stack.push(FmtItem::Lit(" "));
                            stack.push(FmtItem::Val(h));
                        }
                    }
                    CssColor::Oklch { l, c, h, alpha } => {
                        out.push_str("oklch(");
                        stack.push(FmtItem::Lit(")"));
                        if let Some(a) = alpha {
                            stack.push(FmtItem::Val(a));
                            stack.push(FmtItem::Lit(" / "));
                        }
                        stack.push(FmtItem::Val(h));
                        stack.push(FmtItem::Lit(" "));
                        stack.push(FmtItem::Val(c));
                        stack.push(FmtItem::Lit(" "));
                        stack.push(FmtItem::Val(l));
                    }
                    CssColor::ColorMix {
                        space,
                        hue_method,
                        left,
                        right,
                    } => {
                        out.push_str("color-mix(in ");
                        out.push_str(color_space_css_name(*space));
                        if let Some(m) = hue_method {
                            out.push_str(match m {
                                zenui_css_ir::value::HueInterpolationMethod::Shorter => {
                                    " shorter hue"
                                }
                                zenui_css_ir::value::HueInterpolationMethod::Longer => {
                                    " longer hue"
                                }
                                zenui_css_ir::value::HueInterpolationMethod::Increasing => {
                                    " increasing hue"
                                }
                                zenui_css_ir::value::HueInterpolationMethod::Decreasing => {
                                    " decreasing hue"
                                }
                            });
                        }
                        out.push_str(", ");
                        stack.push(FmtItem::Lit(")"));
                        push_color_mix_stop(&mut stack, right);
                        stack.push(FmtItem::Lit(", "));
                        push_color_mix_stop(&mut stack, left);
                    }
                },
                CssValue::Var {
                    name,
                    fallback,
                    fallback_raw,
                } => {
                    out.push_str("var(");
                    out.push_str(name);
                    match (fallback_raw, fallback) {
                        (Some(raw), _) => {
                            out.push_str(", ");
                            out.push_str(raw);
                            out.push(')');
                        }
                        (None, Some(fb)) => {
                            out.push_str(", ");
                            stack.push(FmtItem::Lit(")"));
                            stack.push(FmtItem::Val(fb));
                        }
                        (None, None) => {
                            out.push(')');
                        }
                    }
                }
                CssValue::Calc(expr) => stack.push(FmtItem::CalcOuter(expr)),
                CssValue::Ratio {
                    numerator,
                    denominator,
                } => {
                    let _ = write!(out, "{numerator} / {denominator}");
                }
                CssValue::Function { name, args } => {
                    out.push_str(name);
                    out.push('(');
                    stack.push(FmtItem::Lit(")"));
                    if !args.is_empty() {
                        stack.push(FmtItem::ValSlice {
                            items: args,
                            sep: ", ",
                            need_sep: false,
                        });
                    }
                }
                CssValue::ParenBlock(inner) => {
                    out.push('(');
                    stack.push(FmtItem::Lit(")"));
                    stack.push(FmtItem::Val(inner));
                }
                CssValue::BracketBlock(inner) => {
                    out.push('[');
                    stack.push(FmtItem::Lit("]"));
                    stack.push(FmtItem::Val(inner));
                }
                CssValue::RawTokens(raw) => {
                    out.push_str(raw);
                }
                CssValue::List { separator, items } => {
                    let sep = match separator {
                        ListSeparator::Space => " ",
                        ListSeparator::Comma => ", ",
                    };
                    if !items.is_empty() {
                        stack.push(FmtItem::ValSlice {
                            items,
                            sep,
                            need_sep: false,
                        });
                    }
                }
                CssValue::Delim(ch) => {
                    out.push(*ch);
                }
                CssValue::Hash(h) => {
                    out.push('#');
                    out.push_str(h);
                }
            },
        }
        if out.overflowed {
            return false;
        }
    }
    !out.overflowed
}

/// 在严格字节容量预算内将 `CssValue` 迭代还原为合法 CSS 源码串（零调用栈递归、绝不超额扩容）。
pub(crate) fn try_serialize_css_value_raw_bounded(
    val: &CssValue,
    max_bytes: usize,
) -> Option<String> {
    let mut out = BoundedFmtBuf::new(max_bytes);
    if run_fmt_stack(vec![FmtItem::Val(val)], &mut out) {
        Some(out.buf)
    } else {
        None
    }
}

/// 将 `CssValue` 迭代单缓冲还原为合法 CSS 源码串（零调用栈递归、O(N) 线性分配）。
pub(crate) fn serialize_css_value_raw(val: &CssValue) -> String {
    try_serialize_css_value_raw_bounded(val, usize::MAX).unwrap_or_default()
}

/// 从属性无关值解析器产出的 [`CssValue`] 提取保留原始 ASCII 大小写的标识符文本（还原被提前归类为命名色、
/// 系统色或 `currentcolor` 的合法标识符，如 `Field`、`Canvas`、`Mark`、`Red`、`currentColor`）。
pub(crate) fn extract_ident_text(v: &CssValue) -> Option<Cow<'_, str>> {
    match v {
        CssValue::Ident(s) => Some(Cow::Borrowed(s.as_str())),
        CssValue::Color(c) => c.ident_text().map(Cow::Borrowed),
        _ => None,
    }
}

/// 提取合法的 CSS `<custom-ident>`（拒绝 CSS 全局关键字、`default` 及属性特定保留字）。
pub(crate) fn extract_custom_ident_excluding<'a>(
    v: &'a CssValue,
    extra_forbidden: &[&str],
) -> Option<Cow<'a, str>> {
    let text = extract_ident_text(v)?;
    let lower = text.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
    ) || extra_forbidden.contains(&lower.as_str())
    {
        return None;
    }
    Some(text)
}

/// 判断标准属性是否在 `CURRENT` 能力校验中对原始 `<integer>` 词法进行复分词校验。
pub(crate) const fn is_integer_sensitive_property(prop: StandardProperty) -> bool {
    use StandardProperty as P;
    matches!(
        prop,
        P::ZIndex
            | P::Order
            | P::ColumnCount
            | P::Columns
            | P::WebkitLineClamp
            | P::GridColumn
            | P::GridRow
            | P::GridArea
            | P::GridColumnStart
            | P::GridColumnEnd
            | P::GridRowStart
            | P::GridRowEnd
            | P::GridTemplateColumns
            | P::GridTemplateRows
            | P::GridTemplate
            | P::Grid
            | P::TransitionTimingFunction
            | P::Transition
            | P::AnimationTimingFunction
            | P::Animation
            | P::FontFeatureSettings
    )
}

/// 转义任意文本为合法 CSS 双引号字符串字面量（按 CSSOM 字符串序列化转义全部 ASCII 控制字符、`\`、`"` 与 `\0`）。
pub(crate) fn escape_css_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\fffd "),
            '\x01'..='\x1F' | '\x7F' => {
                let _ = write!(out, "\\{:x} ", ch as u32);
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// 栈上小缓冲 ASCII 小写折叠（零堆分配；超出缓冲长度返回 `None`）。
pub(crate) fn ascii_lower_stack<'a>(s: &str, buf: &'a mut [u8]) -> Option<&'a str> {
    let bytes = s.as_bytes();
    if bytes.len() > buf.len() || !bytes.is_ascii() {
        return None;
    }
    for (dst, &b) in buf.iter_mut().zip(bytes) {
        *dst = b.to_ascii_lowercase();
    }
    std::str::from_utf8(&buf[..bytes.len()]).ok()
}

fn has_var_in_raw(raw: &str) -> bool {
    #[cfg(feature = "runtime-css")]
    {
        super::resolve_var::has_real_var_token(raw)
    }
    #[cfg(not(feature = "runtime-css"))]
    {
        raw.as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"var("))
    }
}

fn has_attr_in_raw(raw: &str) -> bool {
    #[cfg(feature = "runtime-css")]
    {
        super::resolve_var::has_real_attr_token(raw)
    }
    #[cfg(not(feature = "runtime-css"))]
    {
        raw.as_bytes()
            .windows(5)
            .any(|w| w.eq_ignore_ascii_case(b"attr("))
    }
}

/// 判定原始文本是否为单个严格 `<integer>` 记号（拒绝 `1.0`、`1e2` 等非整数词法）。
pub(crate) fn is_strict_integer_raw(raw: &str) -> bool {
    #[cfg(feature = "runtime-css")]
    {
        let Ok(tokens) = tokenize(raw) else {
            return false;
        };
        let mut non_ws = tokens
            .iter()
            .filter(|t| !matches!(t.token, CssToken::Whitespace));
        let Some(first) = non_ws.next() else {
            return false;
        };
        if non_ws.next().is_some() {
            return false;
        }
        matches!(first.token, CssToken::Number { is_int: true, .. })
    }
    #[cfg(not(feature = "runtime-css"))]
    {
        let s = raw.trim_ascii();
        let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    }
}

/// 将诊断文本按 UTF-8 字符边界截断至 `max_bytes` 字节内。
pub(crate) fn truncate_diag_text(s: &str, max_bytes: usize) -> std::borrow::Cow<'_, str> {
    if s.len() <= max_bytes {
        std::borrow::Cow::Borrowed(s)
    } else {
        let mut end = max_bytes;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        std::borrow::Cow::Owned(format!("{}...", &s[..end]))
    }
}

/// 判断标准属性是否对原始 `<integer>` 词法敏感且当前原文包含非整数数字记号（如 `2.0`、`1e2`）。
///
/// 正常整数与普通属性命中字节快路径零分词开销；仅当上述 21 个严格整数敏感属性出现非整数数字词素时
/// 跳过紧凑 `Value` 压缩并保留原始文本，防止回序列化把 `2.0` 抹平为 `2` 绕过整数校验。
pub(crate) fn needs_raw_lexeme_preservation(prop: StandardProperty, raw: &str) -> bool {
    if !is_integer_sensitive_property(prop) || !raw.bytes().any(|b| matches!(b, b'.' | b'e' | b'E'))
    {
        return false;
    }
    #[cfg(feature = "runtime-css")]
    {
        tokenize(raw).is_ok_and(|tokens| {
            tokens
                .iter()
                .any(|t| matches!(t.token, CssToken::Number { is_int: false, .. }))
        })
    }
    #[cfg(not(feature = "runtime-css"))]
    {
        // 静态模式下保守对整数敏感属性中包含 `.`/`e`/`E` 的原文保留词素。
        true
    }
}
