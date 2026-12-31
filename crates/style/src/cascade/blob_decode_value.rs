//! ZCS1 / ZCI1 二进制载荷的 `CssValue` / `CssColor` / `CalcExpr` 显式迭代解码子模块。
//!
//! 全程使用堆上显式帧栈（零调用栈递归），同时分别约束语义容器深度（`MAX_VALUE_NESTING_DEPTH`）、
//! 连续 `List` 嵌套形态与单个 `calc()` 段的深度/运算符预算（`MAX_SINGLE_CALC_DEPTH` / `MAX_SINGLE_CALC_OPS`），
//! 并在每次帧压栈与字符串/集合分配前向 [`BlobReader::charge_bytes`] 记账。

use zenui_css_value_parse::at_rule::render_tokens_raw;
use zenui_css_value_parse::lexer::tokenize;
use zenui_css_value_parse::value::{
    CalcExpr, CalcMathArg, ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod,
    ListSeparator, SystemColor, Unit, lookup_named_color, named_color_by_index, parse_hex_color,
    parse_value_tokens, validate_declaration_value_tokens,
};

use super::super::blob_codec::{
    BlobReader, MAX_MATH_FN_ARGS, MAX_SINGLE_CALC_DEPTH, MAX_SINGLE_CALC_OPS,
    MAX_VALUE_NESTING_DEPTH, MAX_VALUE_STACK_FRAMES, StringTable, UNIT_OTHER_TAG,
    tag_to_fixed_unit, u8_to_calc_const, u8_to_color_space, u8_to_css_sys_color, u8_to_css_wide_kw,
    u8_to_hue_method, u8_to_list_sep,
};
use super::super::property::PropertyId;
use super::super::sheet::SheetParseError;
use super::super::value::{DeclInternError, MAX_INTERNED_VALUE_BYTES};
use super::{bad, opt_str_at};

fn read_unit(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<Unit, SheetParseError> {
    let tag = r.read_u8()?;
    if tag == UNIT_OTHER_TAG {
        let s = r.read_owned_str(strings)?;
        // `Unit::from_css` 仅将小写且不在固定单位表内的名称落入 `Unit::Other`；
        // 禁止将 `px`/`PX` 等标准单位伪装为 `Unit::Other` 以免在全局 `VALUE_POOL` 键空间碰撞投毒。
        if s.is_empty()
            || s.bytes().any(|b| b.is_ascii_uppercase())
            || (s.len() <= 16 && !matches!(Unit::from_css(&s), Unit::Other(_)))
        {
            return Err(bad("invalid custom Unit name in compiled style blob"));
        }
        Ok(Unit::Other(s))
    } else {
        tag_to_fixed_unit(tag).ok_or_else(|| bad("invalid Unit tag in compiled style blob"))
    }
}

fn validate_var_fallback_raw(
    r: &BlobReader<'_>,
    fb_raw: &str,
    fb: &CssValue,
) -> Result<(), SheetParseError> {
    if fb_raw.len() > MAX_INTERNED_VALUE_BYTES {
        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
    }
    r.check_css_tokenize_transient(fb_raw, true, 3)?;
    let tokens = tokenize(fb_raw)
        .map_err(|_| bad("invalid var() fallback_raw syntax in compiled style blob"))?;
    validate_declaration_value_tokens(&tokens, 0, true)
        .map_err(|_| bad("invalid var() fallback_raw syntax in compiled style blob"))?;
    if render_tokens_raw(&tokens) != fb_raw {
        return Err(bad(
            "non-canonical var() fallback_raw text in compiled style blob",
        ));
    }
    let matches = match parse_value_tokens(&tokens) {
        Ok(parsed) => parsed == *fb,
        Err(_) => matches!(fb, CssValue::RawTokens(raw_s) if raw_s == fb_raw),
    };
    if !matches {
        return Err(bad(
            "var() fallback_raw disagrees with decoded fallback AST in compiled style blob",
        ));
    }
    Ok(())
}

fn validate_var_name(name: &str) -> Result<(), SheetParseError> {
    if !PropertyId::is_valid_custom_name(name) {
        return Err(bad(
            "invalid var() custom property name in compiled style blob",
        ));
    }
    Ok(())
}

fn is_valid_calc_math_fn_name(name: &str) -> bool {
    matches!(
        name,
        "clamp"
            | "round"
            | "mod"
            | "rem"
            | "atan2"
            | "pow"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "sqrt"
            | "exp"
            | "abs"
            | "sign"
            | "log"
            | "hypot"
    )
}

#[derive(Clone, Copy)]
enum Want {
    Val,
    Calc,
    MathArg,
}

enum DecodedNode {
    Val(CssValue),
    Calc(CalcExpr),
}

#[derive(Clone, Copy)]
enum CalcBinOp {
    Add,
    Sub,
    Mul,
    Div,
}

enum TriChannelKind {
    Rgb,
    Hsl { legacy_comma: bool },
    Oklch,
}

enum TriChannelStage {
    First,
    Second(Box<CssValue>),
    Third(Box<CssValue>, Box<CssValue>),
    Alpha(Box<CssValue>, Box<CssValue>, Box<CssValue>),
}

enum ColorMixStage {
    LeftColor,
    LeftPct {
        lc: CssValue,
    },
    RightColor {
        lc: CssValue,
        lp: Option<CssValue>,
    },
    RightPct {
        lc: CssValue,
        lp: Option<CssValue>,
        rc: CssValue,
    },
}

struct CalcSeg {
    depth: usize,
    ops: usize,
}

enum ValueFrame {
    CssVar {
        name: String,
    },
    WrapCalc,
    Function {
        name: String,
        args: Vec<CssValue>,
        remaining: usize,
    },
    List {
        separator: ListSeparator,
        items: Vec<CssValue>,
        remaining: usize,
    },
    ParenBlock,
    BracketBlock,
    TriColor {
        kind: TriChannelKind,
        stage: TriChannelStage,
    },
    ColorMix {
        space: ColorSpace,
        hue_method: Option<HueInterpolationMethod>,
        stage: ColorMixStage,
    },
    CalcVar {
        name: String,
    },
    CalcNeg,
    CalcBin {
        op: CalcBinOp,
        lhs: Option<Box<CalcExpr>>,
    },
    CalcList {
        is_max: bool,
        items: Vec<CalcExpr>,
        remaining: usize,
    },
    CalcClamp {
        a: Option<Box<CalcExpr>>,
        b: Option<Box<CalcExpr>>,
    },
    CalcMathFn {
        name: String,
        args: Vec<CalcMathArg>,
        remaining: usize,
    },
}

fn push_value_frame(
    frames: &mut Vec<ValueFrame>,
    r: &mut BlobReader<'_>,
    frame: ValueFrame,
    extra_bytes: usize,
) -> Result<(), SheetParseError> {
    if frames.len() >= MAX_VALUE_STACK_FRAMES {
        return Err(bad("compiled style blob nesting depth exceeds limit"));
    }
    r.charge_bytes(48usize.saturating_add(extra_bytes))?;
    frames.push(frame);
    Ok(())
}

fn enter_value_depth(value_depth: &mut usize) -> Result<(), SheetParseError> {
    if *value_depth >= MAX_VALUE_NESTING_DEPTH {
        return Err(bad("compiled style blob value nesting depth exceeds limit"));
    }
    *value_depth += 1;
    Ok(())
}

fn enter_calc_ops(calc_seg_stack: &mut [CalcSeg], op_count: usize) -> Result<(), SheetParseError> {
    let seg = calc_seg_stack
        .last_mut()
        .ok_or_else(|| bad("internal calc segment stack underflow"))?;
    if seg.depth >= MAX_SINGLE_CALC_DEPTH {
        return Err(bad("compiled style blob calc nesting depth exceeds limit"));
    }
    if op_count > 0 {
        let next_ops = seg.ops.saturating_add(op_count);
        if next_ops > MAX_SINGLE_CALC_OPS {
            return Err(bad("compiled style blob calc operator count exceeds limit"));
        }
        seg.ops = next_ops;
    }
    seg.depth += 1;
    Ok(())
}

fn leave_calc_op(calc_seg_stack: &mut [CalcSeg]) {
    if let Some(seg) = calc_seg_stack.last_mut() {
        seg.depth = seg.depth.saturating_sub(1);
    }
}

pub(super) fn read_css_value(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    validate_fallback_raw: bool,
) -> Result<CssValue, SheetParseError> {
    let mut frames: Vec<ValueFrame> = Vec::new();
    let mut value_depth = 0usize;
    let mut calc_seg_stack: Vec<CalcSeg> = Vec::new();
    let mut want = Want::Val;

    loop {
        let mut completed: DecodedNode = match want {
            Want::Val => {
                r.charge_bytes(16)?;
                match r.read_u8()? {
                    0 => DecodedNode::Val(CssValue::Empty),
                    1 => DecodedNode::Val(CssValue::Wide(
                        u8_to_css_wide_kw(r.read_u8()?)
                            .ok_or_else(|| bad("invalid CssWideKeyword tag"))?,
                    )),
                    2 => {
                        let s = r.read_owned_str(strings)?;
                        if s.is_empty() {
                            return Err(bad("empty CssValue::Ident in compiled style blob"));
                        }
                        if s.len() <= 32 {
                            let lower = s.to_ascii_lowercase();
                            if matches!(
                                lower.as_str(),
                                "initial"
                                    | "inherit"
                                    | "unset"
                                    | "revert"
                                    | "revert-layer"
                                    | "currentcolor"
                                    | "-webkit-link"
                                    | "-webkit-activelink"
                            ) || SystemColor::from_css(&lower).is_some()
                                || lookup_named_color(&lower).is_some()
                            {
                                return Err(bad(
                                    "non-canonical keyword or color encoded as CssValue::Ident in compiled style blob",
                                ));
                            }
                        }
                        DecodedNode::Val(CssValue::Ident(s))
                    }
                    3 => DecodedNode::Val(CssValue::String(r.read_owned_str(strings)?)),
                    4 => DecodedNode::Val(CssValue::Number(r.read_f64()?)),
                    5 => DecodedNode::Val(CssValue::Percentage(r.read_f64()?)),
                    6 => DecodedNode::Val(CssValue::Dimension {
                        value: r.read_f64()?,
                        unit: read_unit(r, strings)?,
                    }),
                    7 => match read_css_color_start(r, strings, &mut frames, &mut value_depth)? {
                        Some(color) => DecodedNode::Val(CssValue::Color(color)),
                        None => {
                            want = Want::Val;
                            continue;
                        }
                    },
                    8 => {
                        let name = r.read_owned_str(strings)?;
                        validate_var_name(&name)?;
                        if r.read_bool()? {
                            enter_value_depth(&mut value_depth)?;
                            push_value_frame(
                                &mut frames,
                                r,
                                ValueFrame::CssVar { name },
                                std::mem::size_of::<CssValue>(),
                            )?;
                            want = Want::Val;
                            continue;
                        }
                        let fallback_raw = r.read_opt_owned_str(strings)?;
                        if fallback_raw.is_some() {
                            return Err(bad(
                                "var() without fallback must not carry fallback_raw in compiled style blob",
                            ));
                        }
                        DecodedNode::Val(CssValue::Var {
                            name,
                            fallback: None,
                            fallback_raw: None,
                        })
                    }
                    9 => {
                        enter_value_depth(&mut value_depth)?;
                        push_value_frame(&mut frames, r, ValueFrame::WrapCalc, 0)?;
                        calc_seg_stack.push(CalcSeg { depth: 0, ops: 0 });
                        want = Want::Calc;
                        continue;
                    }
                    10 => DecodedNode::Val(CssValue::Ratio {
                        numerator: r.read_f64()?,
                        denominator: r.read_f64()?,
                    }),
                    11 => {
                        let name = r.read_owned_str(strings)?;
                        if name.is_empty()
                            || name.bytes().any(|b| b.is_ascii_uppercase())
                            || name == "var"
                        {
                            return Err(bad(
                                "invalid CssValue::Function name in compiled style blob",
                            ));
                        }
                        let n = r.read_count::<CssValue>(usize::MAX)?;
                        if n == 0 {
                            DecodedNode::Val(CssValue::Function {
                                name,
                                args: Vec::new(),
                            })
                        } else {
                            enter_value_depth(&mut value_depth)?;
                            push_value_frame(
                                &mut frames,
                                r,
                                ValueFrame::Function {
                                    name,
                                    args: Vec::with_capacity(n),
                                    remaining: n,
                                },
                                0,
                            )?;
                            want = Want::Val;
                            continue;
                        }
                    }
                    12 => {
                        let separator = u8_to_list_sep(r.read_u8()?)
                            .ok_or_else(|| bad("invalid ListSeparator tag"))?;
                        // `zenui-css` 最多产生两层列表（顶层 Comma -> 内层 Space），拒绝任意深度的连续 List 链。
                        if matches!(
                            (separator, frames.last()),
                            (ListSeparator::Comma, Some(ValueFrame::List { .. }))
                                | (
                                    ListSeparator::Space,
                                    Some(ValueFrame::List {
                                        separator: ListSeparator::Space,
                                        ..
                                    })
                                )
                        ) {
                            return Err(bad(
                                "invalid nested CssValue::List shape in compiled style blob",
                            ));
                        }
                        let n = r.read_count::<CssValue>(usize::MAX)?;
                        if n < 2 {
                            return Err(bad(
                                "CssValue::List requires at least two items in compiled style blob",
                            ));
                        }
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::List {
                                separator,
                                items: Vec::with_capacity(n),
                                remaining: n,
                            },
                            0,
                        )?;
                        want = Want::Val;
                        continue;
                    }
                    13 => {
                        let code = r.read_u32()?;
                        let ch = char::from_u32(code).ok_or_else(|| bad("invalid Delim char"))?;
                        DecodedNode::Val(CssValue::Delim(ch))
                    }
                    14 => {
                        let h = r.read_owned_str(strings)?;
                        if h.is_empty() || parse_hex_color(&h).is_some() {
                            return Err(bad("invalid CssValue::Hash in compiled style blob"));
                        }
                        DecodedNode::Val(CssValue::Hash(h))
                    }
                    15 => {
                        enter_value_depth(&mut value_depth)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::ParenBlock,
                            std::mem::size_of::<CssValue>(),
                        )?;
                        want = Want::Val;
                        continue;
                    }
                    16 => {
                        enter_value_depth(&mut value_depth)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::BracketBlock,
                            std::mem::size_of::<CssValue>(),
                        )?;
                        want = Want::Val;
                        continue;
                    }
                    17 => {
                        let raw_s = strings.get(r.read_varint()?)?;
                        if raw_s.len() > MAX_INTERNED_VALUE_BYTES {
                            return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                        }
                        r.charge_bytes(raw_s.len())?;
                        if validate_fallback_raw {
                            match frames.last() {
                                Some(ValueFrame::CssVar { .. } | ValueFrame::CalcVar { .. }) => {
                                    // 回退原文将在弹出对应 Var 帧时由 `validate_var_fallback_raw` 统一核验。
                                }
                                Some(ValueFrame::Function { name, .. }) if name == "attr" => {
                                    r.check_css_tokenize_transient(raw_s, false, 2)?;
                                    let tokens = tokenize(raw_s).map_err(|_| {
                                        bad("invalid attr() RawTokens syntax in compiled style blob")
                                    })?;
                                    validate_declaration_value_tokens(&tokens, 0, true).map_err(
                                        |_| {
                                            bad(
                                                "invalid attr() RawTokens syntax in compiled style blob",
                                            )
                                        },
                                    )?;
                                    if render_tokens_raw(&tokens) != raw_s {
                                        return Err(bad(
                                            "non-canonical attr() RawTokens text in compiled style blob",
                                        ));
                                    }
                                }
                                _ => {
                                    return Err(bad(
                                        "unexpected CssValue::RawTokens outside var()/attr() or raw-backed pool entry in compiled style blob",
                                    ));
                                }
                            }
                        }
                        DecodedNode::Val(CssValue::RawTokens(raw_s.to_owned()))
                    }
                    _ => return Err(bad("invalid CssValue tag in compiled style blob")),
                }
            }
            Want::Calc => {
                r.charge_bytes(16)?;
                match r.read_u8()? {
                    0 => DecodedNode::Calc(CalcExpr::Number(r.read_f64()?)),
                    1 => DecodedNode::Calc(CalcExpr::Const(
                        u8_to_calc_const(r.read_u8()?)
                            .ok_or_else(|| bad("invalid CalcConst tag"))?,
                    )),
                    2 => DecodedNode::Calc(CalcExpr::Percentage(r.read_f64()?)),
                    3 => DecodedNode::Calc(CalcExpr::Dimension {
                        value: r.read_f64()?,
                        unit: read_unit(r, strings)?,
                    }),
                    4 => DecodedNode::Calc(CalcExpr::SizeKeyword),
                    5 => {
                        let name = r.read_owned_str(strings)?;
                        validate_var_name(&name)?;
                        if r.read_bool()? {
                            enter_value_depth(&mut value_depth)?;
                            push_value_frame(
                                &mut frames,
                                r,
                                ValueFrame::CalcVar { name },
                                std::mem::size_of::<CssValue>(),
                            )?;
                            want = Want::Val;
                            continue;
                        }
                        let fallback_raw = r.read_opt_owned_str(strings)?;
                        if fallback_raw.is_some() {
                            return Err(bad(
                                "calc var() without fallback must not carry fallback_raw in compiled style blob",
                            ));
                        }
                        DecodedNode::Calc(CalcExpr::Var {
                            name,
                            fallback: None,
                            fallback_raw: None,
                        })
                    }
                    6 => {
                        enter_calc_ops(&mut calc_seg_stack, 0)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcNeg,
                            std::mem::size_of::<CalcExpr>(),
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    7 => {
                        enter_calc_ops(&mut calc_seg_stack, 1)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcBin {
                                op: CalcBinOp::Add,
                                lhs: None,
                            },
                            std::mem::size_of::<CalcExpr>().saturating_mul(2),
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    8 => {
                        enter_calc_ops(&mut calc_seg_stack, 1)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcBin {
                                op: CalcBinOp::Sub,
                                lhs: None,
                            },
                            std::mem::size_of::<CalcExpr>().saturating_mul(2),
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    9 => {
                        enter_calc_ops(&mut calc_seg_stack, 1)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcBin {
                                op: CalcBinOp::Mul,
                                lhs: None,
                            },
                            std::mem::size_of::<CalcExpr>().saturating_mul(2),
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    10 => {
                        enter_calc_ops(&mut calc_seg_stack, 1)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcBin {
                                op: CalcBinOp::Div,
                                lhs: None,
                            },
                            std::mem::size_of::<CalcExpr>().saturating_mul(2),
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    11 => {
                        let n = r.read_count::<CalcExpr>(MAX_MATH_FN_ARGS)?;
                        if n == 0 {
                            return Err(bad("empty CalcExpr::Min in compiled style blob"));
                        }
                        // `clamp(none, a, b)` 在解析期只消耗 1 次 op 并去糖为 2 元 `Min`，3 元及以上必按参数数计费。
                        enter_calc_ops(&mut calc_seg_stack, if n <= 2 { 1 } else { n })?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcList {
                                is_max: false,
                                items: Vec::with_capacity(n),
                                remaining: n,
                            },
                            0,
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    12 => {
                        let n = r.read_count::<CalcExpr>(MAX_MATH_FN_ARGS)?;
                        if n == 0 {
                            return Err(bad("empty CalcExpr::Max in compiled style blob"));
                        }
                        enter_calc_ops(&mut calc_seg_stack, if n <= 2 { 1 } else { n })?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcList {
                                is_max: true,
                                items: Vec::with_capacity(n),
                                remaining: n,
                            },
                            0,
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    13 => {
                        enter_calc_ops(&mut calc_seg_stack, 1)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcClamp { a: None, b: None },
                            std::mem::size_of::<CalcExpr>().saturating_mul(3),
                        )?;
                        want = Want::Calc;
                        continue;
                    }
                    14 => {
                        let name = r.read_owned_str(strings)?;
                        if !is_valid_calc_math_fn_name(&name) {
                            return Err(bad(
                                "invalid CalcExpr::MathFn name in compiled style blob",
                            ));
                        }
                        let n = r.read_count::<CalcMathArg>(MAX_MATH_FN_ARGS)?;
                        let (min_arity, max_arity, op_cost) = match name.as_str() {
                            "clamp" => (1, 2, 1),
                            "round" => (1, 3, 1),
                            "mod" | "rem" | "atan2" | "pow" | "log" => (1, 2, n),
                            "hypot" => (1, MAX_MATH_FN_ARGS, n),
                            _ => (1, 1, n),
                        };
                        if n < min_arity || n > max_arity {
                            return Err(bad(
                                "CalcExpr::MathFn argument count out of range in compiled style blob",
                            ));
                        }
                        enter_calc_ops(&mut calc_seg_stack, op_cost)?;
                        push_value_frame(
                            &mut frames,
                            r,
                            ValueFrame::CalcMathFn {
                                name,
                                args: Vec::with_capacity(n),
                                remaining: n,
                            },
                            0,
                        )?;
                        want = Want::MathArg;
                        continue;
                    }
                    _ => return Err(bad("invalid CalcExpr tag in compiled style blob")),
                }
            }
            Want::MathArg => match r.read_u8()? {
                0 => {
                    let kw = r.read_owned_str(strings)?;
                    let Some(ValueFrame::CalcMathFn {
                        name,
                        args,
                        remaining,
                    }) = frames.last_mut()
                    else {
                        return Err(bad("internal math arg frame mismatch"));
                    };
                    let total_args = args.len() + *remaining;
                    let valid_kw = match name.as_str() {
                        "clamp" => {
                            total_args == 2
                                && kw == "none"
                                && !args.iter().any(|a| matches!(a, CalcMathArg::Keyword(_)))
                        }
                        "round" => {
                            args.is_empty()
                                && (2..=3).contains(&total_args)
                                && matches!(kw.as_str(), "nearest" | "up" | "down" | "to-zero")
                        }
                        _ => false,
                    };
                    if !valid_kw {
                        return Err(bad("invalid CalcMathArg::Keyword in compiled style blob"));
                    }
                    args.push(CalcMathArg::Keyword(kw));
                    *remaining -= 1;
                    if *remaining > 0 {
                        want = Want::MathArg;
                        continue;
                    }
                    let Some(ValueFrame::CalcMathFn { name, args, .. }) = frames.pop() else {
                        unreachable!();
                    };
                    leave_calc_op(&mut calc_seg_stack);
                    DecodedNode::Calc(CalcExpr::MathFn { name, args })
                }
                1 => {
                    want = Want::Calc;
                    continue;
                }
                _ => return Err(bad("invalid CalcMathArg tag in compiled style blob")),
            },
        };

        // 沿显式帧栈向上归约已完成节点，直至需要继续读取下一个子节点或整棵值树完成。
        loop {
            let Some(frame) = frames.pop() else {
                return match completed {
                    DecodedNode::Val(v) => Ok(v),
                    DecodedNode::Calc(_) => Err(bad("unexpected root CalcExpr in blob decoder")),
                };
            };
            match (frame, completed) {
                (ValueFrame::CssVar { name }, DecodedNode::Val(fb)) => {
                    value_depth -= 1;
                    let Some(fb_raw) = opt_str_at(strings, r.read_opt_varint()?)? else {
                        return Err(bad(
                            "var() with fallback requires fallback_raw in compiled style blob",
                        ));
                    };
                    if fb_raw.len() > MAX_INTERNED_VALUE_BYTES {
                        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                    }
                    r.charge_bytes(fb_raw.len())?;
                    if validate_fallback_raw {
                        validate_var_fallback_raw(r, fb_raw, &fb)?;
                    }
                    completed = DecodedNode::Val(CssValue::Var {
                        name,
                        fallback: Some(Box::new(fb)),
                        fallback_raw: Some(fb_raw.to_owned()),
                    });
                }
                (ValueFrame::WrapCalc, DecodedNode::Calc(expr)) => {
                    value_depth -= 1;
                    calc_seg_stack.pop();
                    completed = DecodedNode::Val(CssValue::Calc(expr));
                }
                (
                    ValueFrame::Function {
                        name,
                        mut args,
                        mut remaining,
                    },
                    DecodedNode::Val(v),
                ) => {
                    args.push(v);
                    remaining -= 1;
                    if remaining == 0 {
                        value_depth -= 1;
                        completed = DecodedNode::Val(CssValue::Function { name, args });
                    } else {
                        frames.push(ValueFrame::Function {
                            name,
                            args,
                            remaining,
                        });
                        want = Want::Val;
                        break;
                    }
                }
                (
                    ValueFrame::List {
                        separator,
                        mut items,
                        mut remaining,
                    },
                    DecodedNode::Val(v),
                ) => {
                    items.push(v);
                    remaining -= 1;
                    if remaining == 0 {
                        completed = DecodedNode::Val(CssValue::List { separator, items });
                    } else {
                        frames.push(ValueFrame::List {
                            separator,
                            items,
                            remaining,
                        });
                        want = Want::Val;
                        break;
                    }
                }
                (ValueFrame::ParenBlock, DecodedNode::Val(inner)) => {
                    value_depth -= 1;
                    completed = DecodedNode::Val(CssValue::ParenBlock(Box::new(inner)));
                }
                (ValueFrame::BracketBlock, DecodedNode::Val(inner)) => {
                    value_depth -= 1;
                    completed = DecodedNode::Val(CssValue::BracketBlock(Box::new(inner)));
                }
                (ValueFrame::TriColor { kind, stage }, DecodedNode::Val(v)) => match stage {
                    TriChannelStage::First => {
                        frames.push(ValueFrame::TriColor {
                            kind,
                            stage: TriChannelStage::Second(Box::new(v)),
                        });
                        want = Want::Val;
                        break;
                    }
                    TriChannelStage::Second(c1) => {
                        frames.push(ValueFrame::TriColor {
                            kind,
                            stage: TriChannelStage::Third(c1, Box::new(v)),
                        });
                        want = Want::Val;
                        break;
                    }
                    TriChannelStage::Third(c1, c2) => {
                        let c3 = Box::new(v);
                        if r.read_bool()? {
                            frames.push(ValueFrame::TriColor {
                                kind,
                                stage: TriChannelStage::Alpha(c1, c2, c3),
                            });
                            want = Want::Val;
                            break;
                        }
                        value_depth -= 1;
                        completed = DecodedNode::Val(CssValue::Color(finish_tri_color(
                            kind, c1, c2, c3, None,
                        )));
                    }
                    TriChannelStage::Alpha(c1, c2, c3) => {
                        value_depth -= 1;
                        completed = DecodedNode::Val(CssValue::Color(finish_tri_color(
                            kind,
                            c1,
                            c2,
                            c3,
                            Some(Box::new(v)),
                        )));
                    }
                },
                (
                    ValueFrame::ColorMix {
                        space,
                        hue_method,
                        stage,
                    },
                    DecodedNode::Val(v),
                ) => match stage {
                    ColorMixStage::LeftColor => {
                        if r.read_bool()? {
                            frames.push(ValueFrame::ColorMix {
                                space,
                                hue_method,
                                stage: ColorMixStage::LeftPct { lc: v },
                            });
                        } else {
                            frames.push(ValueFrame::ColorMix {
                                space,
                                hue_method,
                                stage: ColorMixStage::RightColor { lc: v, lp: None },
                            });
                        }
                        want = Want::Val;
                        break;
                    }
                    ColorMixStage::LeftPct { lc } => {
                        frames.push(ValueFrame::ColorMix {
                            space,
                            hue_method,
                            stage: ColorMixStage::RightColor { lc, lp: Some(v) },
                        });
                        want = Want::Val;
                        break;
                    }
                    ColorMixStage::RightColor { lc, lp } => {
                        if r.read_bool()? {
                            frames.push(ValueFrame::ColorMix {
                                space,
                                hue_method,
                                stage: ColorMixStage::RightPct { lc, lp, rc: v },
                            });
                            want = Want::Val;
                            break;
                        }
                        value_depth -= 1;
                        completed = DecodedNode::Val(CssValue::Color(CssColor::ColorMix {
                            space,
                            hue_method,
                            left: Box::new(ColorMixStop {
                                color: lc,
                                percentage: lp,
                            }),
                            right: Box::new(ColorMixStop {
                                color: v,
                                percentage: None,
                            }),
                        }));
                    }
                    ColorMixStage::RightPct { lc, lp, rc } => {
                        value_depth -= 1;
                        completed = DecodedNode::Val(CssValue::Color(CssColor::ColorMix {
                            space,
                            hue_method,
                            left: Box::new(ColorMixStop {
                                color: lc,
                                percentage: lp,
                            }),
                            right: Box::new(ColorMixStop {
                                color: rc,
                                percentage: Some(v),
                            }),
                        }));
                    }
                },
                (ValueFrame::CalcVar { name }, DecodedNode::Val(fb)) => {
                    value_depth -= 1;
                    let Some(fb_raw) = opt_str_at(strings, r.read_opt_varint()?)? else {
                        return Err(bad(
                            "calc var() with fallback requires fallback_raw in compiled style blob",
                        ));
                    };
                    if fb_raw.len() > MAX_INTERNED_VALUE_BYTES {
                        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                    }
                    r.charge_bytes(fb_raw.len())?;
                    if validate_fallback_raw {
                        validate_var_fallback_raw(r, fb_raw, &fb)?;
                    }
                    completed = DecodedNode::Calc(CalcExpr::Var {
                        name,
                        fallback: Some(Box::new(fb)),
                        fallback_raw: Some(fb_raw.to_owned()),
                    });
                }
                (ValueFrame::CalcNeg, DecodedNode::Calc(inner)) => {
                    leave_calc_op(&mut calc_seg_stack);
                    completed = DecodedNode::Calc(CalcExpr::Neg(Box::new(inner)));
                }
                (ValueFrame::CalcBin { op, lhs }, DecodedNode::Calc(e)) => match lhs {
                    None => {
                        frames.push(ValueFrame::CalcBin {
                            op,
                            lhs: Some(Box::new(e)),
                        });
                        want = Want::Calc;
                        break;
                    }
                    Some(left) => {
                        leave_calc_op(&mut calc_seg_stack);
                        let right = Box::new(e);
                        let built = match op {
                            CalcBinOp::Add => CalcExpr::Add(left, right),
                            CalcBinOp::Sub => CalcExpr::Sub(left, right),
                            CalcBinOp::Mul => CalcExpr::Mul(left, right),
                            CalcBinOp::Div => CalcExpr::Div(left, right),
                        };
                        completed = DecodedNode::Calc(built);
                    }
                },
                (
                    ValueFrame::CalcList {
                        is_max,
                        mut items,
                        mut remaining,
                    },
                    DecodedNode::Calc(e),
                ) => {
                    items.push(e);
                    remaining -= 1;
                    if remaining == 0 {
                        leave_calc_op(&mut calc_seg_stack);
                        completed = DecodedNode::Calc(if is_max {
                            CalcExpr::Max(items)
                        } else {
                            CalcExpr::Min(items)
                        });
                    } else {
                        frames.push(ValueFrame::CalcList {
                            is_max,
                            items,
                            remaining,
                        });
                        want = Want::Calc;
                        break;
                    }
                }
                (ValueFrame::CalcClamp { a, b }, DecodedNode::Calc(e)) => match (a, b) {
                    (None, _) => {
                        frames.push(ValueFrame::CalcClamp {
                            a: Some(Box::new(e)),
                            b: None,
                        });
                        want = Want::Calc;
                        break;
                    }
                    (Some(a_box), None) => {
                        frames.push(ValueFrame::CalcClamp {
                            a: Some(a_box),
                            b: Some(Box::new(e)),
                        });
                        want = Want::Calc;
                        break;
                    }
                    (Some(a_box), Some(b_box)) => {
                        leave_calc_op(&mut calc_seg_stack);
                        completed = DecodedNode::Calc(CalcExpr::Clamp(a_box, b_box, Box::new(e)));
                    }
                },
                (
                    ValueFrame::CalcMathFn {
                        name,
                        mut args,
                        mut remaining,
                    },
                    DecodedNode::Calc(e),
                ) => {
                    args.push(CalcMathArg::Expr(e));
                    remaining -= 1;
                    if remaining == 0 {
                        leave_calc_op(&mut calc_seg_stack);
                        completed = DecodedNode::Calc(CalcExpr::MathFn { name, args });
                    } else {
                        frames.push(ValueFrame::CalcMathFn {
                            name,
                            args,
                            remaining,
                        });
                        want = Want::MathArg;
                        break;
                    }
                }
                _ => {
                    return Err(bad(
                        "internal decoder state mismatch in compiled style blob",
                    ));
                }
            }
        }
    }
}

fn read_css_color_start(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    frames: &mut Vec<ValueFrame>,
    value_depth: &mut usize,
) -> Result<Option<CssColor>, SheetParseError> {
    match r.read_u8()? {
        0 => {
            let b = r.read_bytes(4)?;
            Ok(Some(CssColor::Hex([b[0], b[1], b[2], b[3]])))
        }
        1 => {
            let idx = r.read_u8()?;
            let (name, rgba) = named_color_by_index(idx)
                .ok_or_else(|| bad("invalid CssColor::Named index in compiled style blob"))?;
            let raw = r.read_opt_box_str(strings)?;
            if let Some(ref raw_s) = raw
                && (raw_s.as_ref() == name || !raw_s.eq_ignore_ascii_case(name))
            {
                return Err(bad(
                    "invalid CssColor::Named raw text in compiled style blob",
                ));
            }
            Ok(Some(CssColor::Named { name, rgba, raw }))
        }
        2 => {
            let raw = r.read_opt_box_str(strings)?;
            if let Some(ref raw_s) = raw
                && (raw_s.as_ref() == "currentcolor" || !raw_s.eq_ignore_ascii_case("currentcolor"))
            {
                return Err(bad(
                    "invalid CssColor::CurrentColor raw text in compiled style blob",
                ));
            }
            Ok(Some(CssColor::CurrentColor(raw)))
        }
        3 => {
            let color = u8_to_css_sys_color(r.read_u8()?)
                .ok_or_else(|| bad("invalid CssColor::System tag"))?;
            let raw = r.read_opt_box_str(strings)?;
            if let Some(ref raw_s) = raw
                && (raw_s.len() > 32
                    || raw_s.as_ref() == color.canonical_lower()
                    || SystemColor::from_css(&raw_s.to_ascii_lowercase()) != Some(color))
            {
                return Err(bad(
                    "invalid CssColor::System raw text in compiled style blob",
                ));
            }
            Ok(Some(CssColor::System { color, raw }))
        }
        4 => {
            let active = r.read_bool()?;
            let raw = r.read_opt_box_str(strings)?;
            let canonical = if active {
                "-webkit-activelink"
            } else {
                "-webkit-link"
            };
            if let Some(ref raw_s) = raw
                && (raw_s.as_ref() == canonical || !raw_s.eq_ignore_ascii_case(canonical))
            {
                return Err(bad(
                    "invalid CssColor::WebkitLink raw text in compiled style blob",
                ));
            }
            Ok(Some(CssColor::WebkitLink { active, raw }))
        }
        5 => {
            enter_value_depth(value_depth)?;
            push_value_frame(
                frames,
                r,
                ValueFrame::TriColor {
                    kind: TriChannelKind::Rgb,
                    stage: TriChannelStage::First,
                },
                std::mem::size_of::<CssValue>().saturating_mul(4),
            )?;
            Ok(None)
        }
        6 => {
            let legacy_comma = r.read_bool()?;
            enter_value_depth(value_depth)?;
            push_value_frame(
                frames,
                r,
                ValueFrame::TriColor {
                    kind: TriChannelKind::Hsl { legacy_comma },
                    stage: TriChannelStage::First,
                },
                std::mem::size_of::<CssValue>().saturating_mul(4),
            )?;
            Ok(None)
        }
        7 => {
            enter_value_depth(value_depth)?;
            push_value_frame(
                frames,
                r,
                ValueFrame::TriColor {
                    kind: TriChannelKind::Oklch,
                    stage: TriChannelStage::First,
                },
                std::mem::size_of::<CssValue>().saturating_mul(4),
            )?;
            Ok(None)
        }
        8 => {
            let space =
                u8_to_color_space(r.read_u8()?).ok_or_else(|| bad("invalid ColorSpace tag"))?;
            let hue_method = match r.read_u8()? {
                0 => None,
                tag => Some(
                    u8_to_hue_method(tag - 1)
                        .ok_or_else(|| bad("invalid HueInterpolationMethod tag"))?,
                ),
            };
            if hue_method.is_some() && !space.is_polar() {
                return Err(bad(
                    "non-polar ColorSpace cannot carry HueInterpolationMethod in compiled style blob",
                ));
            }
            enter_value_depth(value_depth)?;
            push_value_frame(
                frames,
                r,
                ValueFrame::ColorMix {
                    space,
                    hue_method,
                    stage: ColorMixStage::LeftColor,
                },
                std::mem::size_of::<ColorMixStop>().saturating_mul(2),
            )?;
            Ok(None)
        }
        _ => Err(bad("invalid CssColor tag in compiled style blob")),
    }
}

fn finish_tri_color(
    kind: TriChannelKind,
    c1: Box<CssValue>,
    c2: Box<CssValue>,
    c3: Box<CssValue>,
    alpha: Option<Box<CssValue>>,
) -> CssColor {
    match kind {
        TriChannelKind::Rgb => CssColor::Rgb {
            r: c1,
            g: c2,
            b: c3,
            alpha,
        },
        TriChannelKind::Hsl { legacy_comma } => CssColor::Hsl {
            h: c1,
            s: c2,
            l: c3,
            alpha,
            legacy_comma,
        },
        TriChannelKind::Oklch => CssColor::Oklch {
            l: c1,
            c: c2,
            h: c3,
            alpha,
        },
    }
}
