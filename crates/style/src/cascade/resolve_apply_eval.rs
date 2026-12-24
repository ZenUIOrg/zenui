//! 标准长手属性的细粒度求值辅助与计算值规范格式化。

use std::borrow::Cow;
use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator, Unit};

use super::calc_eval::{
    CalcContext, EvalQty, clamp_css_angle_deg, clamp_css_percent, css_clamp_f64,
    css_clamp_non_neg_unbounded, css_saturate_i32, eval_angle_deg_f64, eval_css_qty,
    eval_length_px, eval_px_percent_lp, format_css_number, format_css_px, format_length_percentage,
    format_px_percent_text, make_percent_lp,
};
use super::color_eval::ColorEvalCtx;
use super::computed::{
    AlignVal, AspectRatioVal, BorderStyleVal, ComputedLineHeight, ComputedStyle, Effects,
    FontVariantNumericFlags, LineHeightExact, TextDecorationLineFlags,
};
use super::property::StandardProperty;
pub(crate) use super::resolve_apply_bg::{
    eval_background_attachment_list, eval_blend_mode_list, eval_font_style,
    eval_object_position_value, eval_single_image_fn,
};
use super::resolve_current_color::CurrentColorTemplate;
use super::resolve_current_color_compound::{
    CompiledCompoundKind, CompiledCompoundTemplate, CompiledContentItem,
};
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::serialize_css_value_raw;
use super::shorthand_bg_font::normalize_position_1_or_2;
use super::types::{
    DeferredMathNode, FixedDeg, FixedFactor, FixedMs, FixedPercent, FixedPx, LengthPercentage,
    LengthPercentageOrAuto, MathF64, MathLengthId, SizeValue,
};

pub(crate) fn effects_mut(style: &mut ComputedStyle) -> &mut Effects {
    Arc::make_mut(
        style
            .effects
            .get_or_insert_with(|| Arc::new(Effects::default())),
    )
}

pub(crate) fn eval_integer(value: &CssValue, ctx: &CalcContext) -> Option<i32> {
    match value {
        CssValue::Number(n) => {
            if !n.is_finite() || n.fract() != 0.0 {
                return None;
            }
            Some((*n).clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
        }
        CssValue::Calc(_) => {
            let n = eval_css_qty(value, ctx)?.to_number()?;
            Some(css_saturate_i32(n))
        }
        _ => None,
    }
}

pub(crate) fn eval_lp_opt_text(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
    need_text: bool,
) -> Option<(LengthPercentage, Cow<'static, str>)> {
    let is_calc = matches!(value, CssValue::Calc(_));
    let q = eval_css_qty(value, ctx)?;
    match q {
        EvalQty::Px(px) => {
            if non_negative && px < 0.0 && !is_calc {
                return None;
            }
            let v = if non_negative { px.max(0.0) } else { px };
            let lp = LengthPercentage::Px(FixedPx::from_f64_px(v));
            let txt = if need_text {
                Cow::Owned(format_css_px(v))
            } else {
                Cow::Borrowed("")
            };
            Some((lp, txt))
        }
        EvalQty::Number(0.0) if !is_calc => {
            Some((LengthPercentage::Px(FixedPx::ZERO), Cow::Borrowed("0px")))
        }
        EvalQty::Percent(pct) => {
            if non_negative && pct < 0.0 && !is_calc {
                return None;
            }
            if need_text {
                let (lp, txt) = make_percent_lp(pct, non_negative);
                Some((lp, Cow::Owned(txt)))
            } else {
                let clamped = clamp_css_percent(pct, non_negative);
                Some((
                    LengthPercentage::Percent(FixedPercent::from_f64_percent(clamped)),
                    Cow::Borrowed(""),
                ))
            }
        }
        EvalQty::PxPercent { px, pct } => {
            if need_text {
                let (lp, txt) = eval_px_percent_lp(px, pct, non_negative);
                Some((lp, Cow::Owned(txt)))
            } else {
                let (lp, _) = eval_px_percent_lp(px, pct, non_negative);
                Some((lp, Cow::Borrowed("")))
            }
        }
        EvalQty::DeferredMath(node) => {
            let final_node = if non_negative {
                DeferredMathNode::ClampNonNegative(Box::new(node))
            } else {
                node
            };
            let lp = MathLengthId::try_intern(final_node).map(LengthPercentage::Math)?;
            let txt = if need_text {
                Cow::Owned(format_length_percentage(lp))
            } else {
                Cow::Borrowed("")
            };
            Some((lp, txt))
        }
        _ => None,
    }
}

pub(crate) fn eval_lp(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
) -> Option<(LengthPercentage, String)> {
    let (lp, txt) = eval_lp_opt_text(value, ctx, non_negative, true)?;
    Some((lp, txt.into_owned()))
}

/// 零驻留格式化 `<length-percentage>`（与 [`eval_lp`] 文本完全一致，但不向 `MATH_LENGTHS` 驻留句柄）。
pub(crate) fn format_lp_text(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
) -> Option<String> {
    let is_calc = matches!(value, CssValue::Calc(_));
    let q = eval_css_qty(value, ctx)?;
    match q {
        EvalQty::Px(px) => {
            if non_negative && px < 0.0 && !is_calc {
                return None;
            }
            let v = if non_negative { px.max(0.0) } else { px };
            Some(format_css_px(v))
        }
        EvalQty::Number(0.0) if !is_calc => Some("0px".to_owned()),
        EvalQty::Percent(pct) => {
            if non_negative && pct < 0.0 && !is_calc {
                return None;
            }
            Some(format!(
                "{}%",
                format_css_number(clamp_css_percent(pct, non_negative))
            ))
        }
        EvalQty::PxPercent { px, pct } => Some(format_px_percent_text(px, pct, non_negative)),
        EvalQty::DeferredMath(node) => {
            let final_node = if non_negative {
                DeferredMathNode::ClampNonNegative(Box::new(node))
            } else {
                node
            };
            Some(final_node.to_css_string())
        }
        _ => None,
    }
}

pub(crate) fn eval_lp_or_auto_opt_text(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
    need_text: bool,
) -> Option<(LengthPercentageOrAuto, Cow<'static, str>)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
        return Some((LengthPercentageOrAuto::Auto, Cow::Borrowed("auto")));
    }
    let (lp, txt) = eval_lp_opt_text(value, ctx, non_negative, need_text)?;
    Some((LengthPercentageOrAuto::Value(lp), txt))
}

pub(crate) fn eval_lp_or_auto(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
) -> Option<(LengthPercentageOrAuto, String)> {
    let (v, txt) = eval_lp_or_auto_opt_text(value, ctx, non_negative, true)?;
    Some((v, txt.into_owned()))
}

pub(crate) fn eval_size_opt_text(
    value: &CssValue,
    ctx: &CalcContext,
    is_max: bool,
    allow_content: bool,
    allow_webkit_fill_available: bool,
    need_text: bool,
) -> Option<(SizeValue, Cow<'static, str>)> {
    if let CssValue::Ident(s) = value {
        let matched = if !is_max && s.eq_ignore_ascii_case("auto") {
            Some((SizeValue::Auto, "auto"))
        } else if is_max && s.eq_ignore_ascii_case("none") {
            Some((SizeValue::None, "none"))
        } else if allow_content && s.eq_ignore_ascii_case("content") {
            Some((SizeValue::Content, "content"))
        } else if s.eq_ignore_ascii_case("min-content") {
            Some((SizeValue::MinContent, "min-content"))
        } else if s.eq_ignore_ascii_case("max-content") {
            Some((SizeValue::MaxContent, "max-content"))
        } else if s.eq_ignore_ascii_case("fit-content") {
            Some((SizeValue::FitContent, "fit-content"))
        } else if s.eq_ignore_ascii_case("stretch")
            || (allow_webkit_fill_available && s.eq_ignore_ascii_case("-webkit-fill-available"))
        {
            Some((SizeValue::Stretch, "stretch"))
        } else {
            None
        };
        return matched.map(|(v, kw)| (v, Cow::Borrowed(kw)));
    }
    if matches!(value, CssValue::Function { name, .. } if name.eq_ignore_ascii_case("calc-size")) {
        let (v, txt) = super::calc_size::eval_calc_size(
            value,
            ctx,
            !is_max,
            allow_content,
            allow_webkit_fill_available,
        )?;
        return Some((v, Cow::Owned(txt)));
    }
    let (lp, txt) = eval_lp_opt_text(value, ctx, true, need_text)?;
    Some((SizeValue::Length(lp), txt))
}

pub(crate) fn eval_aspect_ratio(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<(AspectRatioVal, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
        return Some((AspectRatioVal::Auto, "auto".to_owned()));
    }
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (has_auto, rest): (bool, &[CssValue]) = match items {
        [CssValue::Ident(s), tail @ ..] if s.eq_ignore_ascii_case("auto") => (true, tail),
        [head @ .., CssValue::Ident(s)] if s.eq_ignore_ascii_case("auto") => (true, head),
        all => (false, all),
    };
    if rest.is_empty()
        || rest
            .iter()
            .any(|i| matches!(i, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")))
    {
        return None;
    }

    let (n, d) = match rest {
        [
            CssValue::Ratio {
                numerator,
                denominator,
            },
        ] if numerator.is_finite()
            && *numerator >= 0.0
            && denominator.is_finite()
            && *denominator >= 0.0 =>
        {
            (
                css_clamp_non_neg_unbounded(*numerator),
                css_clamp_non_neg_unbounded(*denominator),
            )
        }
        [a, CssValue::Delim('/'), b] => {
            let eval_part = |v: &CssValue| -> Option<f64> {
                let is_calc = matches!(v, CssValue::Calc(_));
                let val = eval_css_qty(v, ctx)?.to_number()?;
                if is_calc || (val.is_finite() && val >= 0.0) {
                    Some(css_clamp_non_neg_unbounded(val))
                } else {
                    None
                }
            };
            (eval_part(a)?, eval_part(b)?)
        }
        [single] => {
            let is_calc = matches!(single, CssValue::Calc(_));
            let val = eval_css_qty(single, ctx)?.to_number()?;
            let n = if is_calc || (val.is_finite() && val >= 0.0) {
                css_clamp_non_neg_unbounded(val)
            } else {
                return None;
            };
            (n, 1.0)
        }
        _ => return None,
    };
    let fn_n = FixedFactor::from_f64(n);
    let fn_d = FixedFactor::from_f64(d);
    if has_auto {
        Some((
            AspectRatioVal::AutoRatio(fn_n, fn_d),
            format!("auto {} / {}", format_css_number(n), format_css_number(d)),
        ))
    } else {
        Some((
            AspectRatioVal::Ratio(fn_n, fn_d),
            format!("{} / {}", format_css_number(n), format_css_number(d)),
        ))
    }
}

pub(crate) fn eval_border_width_opt_text(
    value: &CssValue,
    ctx: &CalcContext,
    need_text: bool,
) -> Option<(FixedPx, Cow<'static, str>)> {
    if let CssValue::Ident(s) = value {
        let (px, kw) = if s.eq_ignore_ascii_case("thin") {
            (1.0, "1px")
        } else if s.eq_ignore_ascii_case("medium") {
            (3.0, "3px")
        } else if s.eq_ignore_ascii_case("thick") {
            (5.0, "5px")
        } else {
            return None;
        };
        return Some((FixedPx::from_f64_px(px), Cow::Borrowed(kw)));
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    let px = eval_length_px(value, ctx)?;
    if px < 0.0 && !is_calc {
        return None;
    }
    let clamped = px.max(0.0);
    let txt = if need_text {
        Cow::Owned(format_css_px(clamped))
    } else {
        Cow::Borrowed("")
    };
    Some((FixedPx::from_f64_px(clamped), txt))
}

pub(crate) fn eval_border_style_opt_text(
    value: &CssValue,
    is_outline: bool,
) -> Option<(BorderStyleVal, Cow<'static, str>)> {
    let CssValue::Ident(s) = value else {
        return None;
    };
    let (v, kw) = if s.eq_ignore_ascii_case("none") {
        (BorderStyleVal::None, "none")
    } else if !is_outline && s.eq_ignore_ascii_case("hidden") {
        (BorderStyleVal::Hidden, "hidden")
    } else if s.eq_ignore_ascii_case("solid") {
        (BorderStyleVal::Solid, "solid")
    } else if s.eq_ignore_ascii_case("dashed") {
        (BorderStyleVal::Dashed, "dashed")
    } else if s.eq_ignore_ascii_case("dotted") {
        (BorderStyleVal::Dotted, "dotted")
    } else if s.eq_ignore_ascii_case("double") {
        (BorderStyleVal::Double, "double")
    } else if s.eq_ignore_ascii_case("groove") {
        (BorderStyleVal::Groove, "groove")
    } else if s.eq_ignore_ascii_case("ridge") {
        (BorderStyleVal::Ridge, "ridge")
    } else if s.eq_ignore_ascii_case("inset") {
        (BorderStyleVal::Inset, "inset")
    } else if s.eq_ignore_ascii_case("outset") {
        (BorderStyleVal::Outset, "outset")
    } else if is_outline && s.eq_ignore_ascii_case("auto") {
        (BorderStyleVal::Auto, "auto")
    } else {
        return None;
    };
    Some((v, Cow::Borrowed(kw)))
}

/// 单一真源对齐属性解析器（供 `decl_validate`、`place-*` 简写与 `resolve_apply` 共同复用）。
pub(crate) fn eval_align_for_prop_cow(
    prop: StandardProperty,
    value: &CssValue,
) -> Option<(AlignVal, Cow<'static, str>)> {
    use StandardProperty as P;
    let (
        allow_auto,
        allow_self_pos,
        allow_space,
        allow_lr,
        allow_legacy,
        allow_baseline,
        allow_last_baseline,
    ) = match prop {
        // Chrome 158（Blink）在 `align-content` 上不接受 `last baseline`，其余 4 个支持基线对齐的属性均接受。
        P::AlignContent => (false, false, true, false, false, true, false),
        P::JustifyContent => (false, false, true, true, false, false, false),
        P::AlignItems => (false, true, false, false, false, true, true),
        P::JustifyItems => (false, true, false, true, true, true, true),
        P::AlignSelf => (true, true, false, false, false, true, true),
        P::JustifySelf => (true, true, false, true, false, true, true),
        _ => return None,
    };
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::List { .. } | CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    fn to_lower_cow(item: &CssValue) -> Option<Cow<'_, str>> {
        let CssValue::Ident(s) = item else {
            return None;
        };
        if s.bytes().any(|b| b.is_ascii_uppercase()) {
            Some(Cow::Owned(s.to_ascii_lowercase()))
        } else {
            Some(Cow::Borrowed(s.as_str()))
        }
    }
    let (p0, p1): (Cow<'_, str>, Option<Cow<'_, str>>) = match items {
        [a] => (to_lower_cow(a)?, None),
        [a, b] => (to_lower_cow(a)?, Some(to_lower_cow(b)?)),
        _ => return None,
    };
    let refs_buf: [&str; 2] = [p0.as_ref(), p1.as_deref().unwrap_or("")];
    let refs: &[&str] = if p1.is_some() {
        &refs_buf[..2]
    } else {
        &refs_buf[..1]
    };
    if allow_legacy {
        match refs {
            ["legacy"] => return Some((AlignVal::Normal, Cow::Borrowed("legacy"))),
            ["legacy", "left"] | ["left", "legacy"] => {
                return Some((AlignVal::Left, Cow::Borrowed("legacy left")));
            }
            ["legacy", "right"] | ["right", "legacy"] => {
                return Some((AlignVal::Right, Cow::Borrowed("legacy right")));
            }
            ["legacy", "center"] | ["center", "legacy"] => {
                return Some((AlignVal::Center, Cow::Borrowed("legacy center")));
            }
            _ => {}
        }
    }
    let mut has_overflow_mod = false;
    let tail: &[&str] = if matches!(refs.first(), Some(&"safe" | &"unsafe")) {
        if refs.len() != 2 {
            return None;
        }
        has_overflow_mod = true;
        &refs[1..]
    } else {
        refs
    };
    let val = match tail {
        ["normal"] if !has_overflow_mod => AlignVal::Normal,
        ["auto"] if allow_auto && !has_overflow_mod => AlignVal::Auto,
        ["stretch"] if !has_overflow_mod => AlignVal::Stretch,
        ["center"] => AlignVal::Center,
        ["start"] => AlignVal::Start,
        ["end"] => AlignVal::End,
        ["self-start"] if allow_self_pos => AlignVal::SelfStart,
        ["self-end"] if allow_self_pos => AlignVal::SelfEnd,
        ["flex-start" | "flow-start"] => AlignVal::FlexStart,
        ["flex-end" | "flow-end"] => AlignVal::FlexEnd,
        ["left"] if allow_lr => AlignVal::Left,
        ["right"] if allow_lr => AlignVal::Right,
        ["baseline"] | ["first", "baseline"] if allow_baseline && !has_overflow_mod => {
            AlignVal::Baseline
        }
        ["last", "baseline"] if allow_last_baseline && !has_overflow_mod => AlignVal::LastBaseline,
        ["space-between"] if allow_space && !has_overflow_mod => AlignVal::SpaceBetween,
        ["space-around"] if allow_space && !has_overflow_mod => AlignVal::SpaceAround,
        ["space-evenly"] if allow_space && !has_overflow_mod => AlignVal::SpaceEvenly,
        _ => return None,
    };
    let canonical = if has_overflow_mod {
        Cow::Owned(format!("{} {}", refs[0], val.as_css_str()))
    } else {
        Cow::Borrowed(val.as_css_str())
    };
    Some((val, canonical))
}

pub(crate) fn eval_align_for_prop(
    prop: StandardProperty,
    value: &CssValue,
) -> Option<(AlignVal, String)> {
    let (v, txt) = eval_align_for_prop_cow(prop, value)?;
    Some((v, txt.into_owned()))
}

pub(crate) fn eval_font_size_opt_text(
    value: &CssValue,
    ctx: &CalcContext,
    need_text: bool,
) -> Option<(FixedPx, Cow<'static, str>)> {
    if let CssValue::Ident(s) = value {
        let base = if s.eq_ignore_ascii_case("xx-small") {
            9.0
        } else if s.eq_ignore_ascii_case("x-small") {
            10.0
        } else if s.eq_ignore_ascii_case("small") {
            13.0
        } else if s.eq_ignore_ascii_case("medium") {
            16.0
        } else if s.eq_ignore_ascii_case("large") {
            18.0
        } else if s.eq_ignore_ascii_case("x-large") {
            24.0
        } else if s.eq_ignore_ascii_case("xx-large") {
            32.0
        } else if s.eq_ignore_ascii_case("xxx-large") {
            48.0
        } else if s.eq_ignore_ascii_case("smaller") {
            let px = ctx.elem_font_size_px / 1.2;
            let txt = if need_text {
                Cow::Owned(format_css_px(px))
            } else {
                Cow::Borrowed("")
            };
            return Some((FixedPx::from_f64_px(px), txt));
        } else if s.eq_ignore_ascii_case("larger") {
            let px = ctx.elem_font_size_px * 1.2;
            let txt = if need_text {
                Cow::Owned(format_css_px(px))
            } else {
                Cow::Borrowed("")
            };
            return Some((FixedPx::from_f64_px(px), txt));
        } else {
            return None;
        };
        let scaled = base * ctx.text_scale;
        let txt = if need_text {
            Cow::Owned(format_css_px(scaled))
        } else {
            Cow::Borrowed("")
        };
        return Some((FixedPx::from_f64_px(scaled), txt));
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    match eval_css_qty(value, ctx)? {
        EvalQty::Px(px) => {
            if px < 0.0 && !is_calc {
                return None;
            }
            let clamped = px.max(0.0);
            let txt = if need_text {
                Cow::Owned(format_css_px(clamped))
            } else {
                Cow::Borrowed("")
            };
            Some((FixedPx::from_f64_px(clamped), txt))
        }
        EvalQty::Percent(pct) => {
            if pct < 0.0 && !is_calc {
                return None;
            }
            let clamped = (ctx.elem_font_size_px * (pct.max(0.0) / 100.0)).max(0.0);
            let txt = if need_text {
                Cow::Owned(format_css_px(clamped))
            } else {
                Cow::Borrowed("")
            };
            Some((FixedPx::from_f64_px(clamped), txt))
        }
        EvalQty::Number(0.0) if !is_calc => Some((FixedPx::ZERO, Cow::Borrowed("0px"))),
        _ => None,
    }
}

pub(crate) fn eval_font_weight(
    value: &CssValue,
    ctx: &CalcContext,
    parent_weight: f64,
) -> Option<f64> {
    if let CssValue::Ident(s) = value {
        return if s.eq_ignore_ascii_case("normal") {
            Some(400.0)
        } else if s.eq_ignore_ascii_case("bold") {
            Some(700.0)
        } else if s.eq_ignore_ascii_case("bolder") {
            Some(if parent_weight < 350.0 {
                400.0
            } else if parent_weight < 550.0 {
                700.0
            } else {
                parent_weight.max(900.0)
            })
        } else if s.eq_ignore_ascii_case("lighter") {
            Some(if parent_weight < 550.0 {
                parent_weight.min(100.0)
            } else if parent_weight < 750.0 {
                400.0
            } else {
                700.0
            })
        } else {
            None
        };
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    let n = eval_css_qty(value, ctx)?.to_number()?;
    if !is_calc && (!n.is_finite() || !(1.0..=1000.0).contains(&n)) {
        return None;
    }
    Some(css_clamp_f64(n, 1.0, 1000.0))
}

pub(crate) fn eval_font_variant_numeric(
    value: &CssValue,
) -> Option<(FontVariantNumericFlags, String)> {
    let mut flags = FontVariantNumericFlags::NORMAL;
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if items.is_empty() {
        return None;
    }
    let (mut seen_fig, mut seen_space, mut seen_frac, mut seen_ord, mut seen_slash) =
        (false, false, false, false, false);
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "ordinal" if !seen_ord => {
                seen_ord = true;
                flags = flags.union(FontVariantNumericFlags::ORDINAL);
            }
            "slashed-zero" if !seen_slash => {
                seen_slash = true;
                flags = flags.union(FontVariantNumericFlags::SLASHED_ZERO);
            }
            "lining-nums" if !seen_fig => {
                seen_fig = true;
                flags = flags.union(FontVariantNumericFlags::LINING_NUMS);
            }
            "oldstyle-nums" if !seen_fig => {
                seen_fig = true;
                flags = flags.union(FontVariantNumericFlags::OLDSTYLE_NUMS);
            }
            "proportional-nums" if !seen_space => {
                seen_space = true;
                flags = flags.union(FontVariantNumericFlags::PROPORTIONAL_NUMS);
            }
            "tabular-nums" if !seen_space => {
                seen_space = true;
                flags = flags.union(FontVariantNumericFlags::TABULAR_NUMS);
            }
            "diagonal-fractions" if !seen_frac => {
                seen_frac = true;
                flags = flags.union(FontVariantNumericFlags::DIAGONAL_FRACTIONS);
            }
            "stacked-fractions" if !seen_frac => {
                seen_frac = true;
                flags = flags.union(FontVariantNumericFlags::STACKED_FRACTIONS);
            }
            "normal" if items.len() == 1 => {
                return Some((FontVariantNumericFlags::NORMAL, "normal".to_owned()));
            }
            _ => return None,
        }
    }
    Some((
        flags,
        super::resolve_format::fmt_font_variant_numeric(flags),
    ))
}

pub(crate) fn eval_line_height_opt_text(
    value: &CssValue,
    ctx: &CalcContext,
    need_text: bool,
) -> Option<(
    ComputedLineHeight,
    Option<LineHeightExact>,
    Cow<'static, str>,
)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal")) {
        return Some((ComputedLineHeight::Normal, None, Cow::Borrowed("normal")));
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    let no_pct_ctx = CalcContext {
        percent_basis_px: None,
        ..*ctx
    };
    let qty = match eval_css_qty(value, &no_pct_ctx) {
        Some(q @ (EvalQty::Percent(_) | EvalQty::Number(_) | EvalQty::Px(_))) => q,
        _ => eval_css_qty(value, ctx)?,
    };
    match qty {
        EvalQty::Number(n) => {
            if n < 0.0 && !is_calc {
                return None;
            }
            let clamped = css_clamp_non_neg_unbounded(n);
            let factor = FixedFactor::from_f64(clamped);
            // 仅当定点 `FixedFactor` 无法无损承载原始倍数时才稀疏装箱 `LineHeightExact`，避免常见 `line-height: 1.5` 触发 `Box<CssomExtras>` 分配。
            let exact = ((factor.to_f64() - clamped).abs() > 1e-12 || clamped > 2000.0)
                .then(|| LineHeightExact::Number(MathF64::from_f64(clamped)));
            let txt = if need_text {
                let used_px = (clamped * ctx.elem_font_size_px).min(f64::from(f32::MAX));
                Cow::Owned(format!("{}px", format_css_number(used_px)))
            } else {
                Cow::Borrowed("")
            };
            Some((ComputedLineHeight::Number(factor), exact, txt))
        }
        EvalQty::Px(px) => {
            if px < 0.0 && !is_calc {
                return None;
            }
            let clamped = if px.is_nan() || px <= 0.0 {
                0.0
            } else {
                px.min(f64::from(super::types::MAX_CSS_PX_VALUE))
            };
            let txt = if need_text {
                Cow::Owned(format_css_px(clamped))
            } else {
                Cow::Borrowed("")
            };
            Some((
                ComputedLineHeight::Px(FixedPx::from_f64_px(clamped)),
                None,
                txt,
            ))
        }
        EvalQty::Percent(pct) => {
            if pct < 0.0 && !is_calc {
                return None;
            }
            let pct_clamped = if pct.is_nan() || pct <= 0.0 {
                0.0
            } else {
                pct.min(f64::from(i32::MAX))
            };
            let px = (ctx.elem_font_size_px * (pct_clamped / 100.0)).max(0.0);
            let exact = (px > f64::from(super::types::MAX_CSS_PX_VALUE))
                .then(|| LineHeightExact::Px(MathF64::from_f64(px)));
            let txt = if need_text {
                Cow::Owned(format!("{}px", format_css_number(px)))
            } else {
                Cow::Borrowed("")
            };
            Some((ComputedLineHeight::Px(FixedPx::from_f64_px(px)), exact, txt))
        }
        _ => None,
    }
}

pub(crate) fn eval_text_decoration_line(
    value: &CssValue,
) -> Option<(TextDecorationLineFlags, String)> {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if items.is_empty() {
        return None;
    }
    let mut flags = TextDecorationLineFlags::NONE;
    let (mut seen_u, mut seen_o, mut seen_lt, mut seen_b) = (false, false, false, false);
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "none" | "spelling-error" | "grammar-error" if items.len() == 1 => {
                return Some((TextDecorationLineFlags::NONE, lower));
            }
            "underline" if !seen_u => {
                seen_u = true;
                flags = flags.union(TextDecorationLineFlags::UNDERLINE);
            }
            "overline" if !seen_o => {
                seen_o = true;
                flags = flags.union(TextDecorationLineFlags::OVERLINE);
            }
            "line-through" if !seen_lt => {
                seen_lt = true;
                flags = flags.union(TextDecorationLineFlags::LINE_THROUGH);
            }
            "blink" if !seen_b => {
                seen_b = true;
            }
            _ => return None,
        }
    }
    let mut parts = Vec::with_capacity(4);
    if seen_u {
        parts.push("underline");
    }
    if seen_o {
        parts.push("overline");
    }
    if seen_lt {
        parts.push("line-through");
    }
    if seen_b {
        parts.push("blink");
    }
    Some((flags, parts.join(" ")))
}

pub(crate) fn eval_translate(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<(Option<(LengthPercentage, LengthPercentage)>, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned()));
    }
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::List { .. } | CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if items.is_empty() || items.len() > 3 {
        return None;
    }
    let (x, x_txt) = eval_lp(&items[0], ctx, false)?;
    let (y, y_txt) = if let Some(second) = items.get(1) {
        eval_lp(second, ctx, false)?
    } else {
        (LengthPercentage::Px(FixedPx::ZERO), "0px".to_owned())
    };
    let z_opt = if let Some(third) = items.get(2) {
        let z_px = eval_length_px(third, ctx)?;
        Some(z_px)
    } else {
        None
    };
    let txt = if let Some(z_px) = z_opt {
        if z_px.abs() >= 1e-9 {
            format!("{x_txt} {y_txt} {}", format_css_px(z_px))
        } else if y == LengthPercentage::Px(FixedPx::ZERO) {
            x_txt
        } else {
            format!("{x_txt} {y_txt}")
        }
    } else if y == LengthPercentage::Px(FixedPx::ZERO) {
        x_txt
    } else {
        format!("{x_txt} {y_txt}")
    };
    Some((Some((x, y)), txt))
}

pub(crate) fn eval_scale(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<(Option<(FixedFactor, FixedFactor)>, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned()));
    }
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::List { .. } | CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if items.is_empty() || items.len() > 3 {
        return None;
    }
    let parse_one = |v: &CssValue| -> Option<f64> {
        match eval_css_qty(v, ctx)? {
            EvalQty::Number(n) => Some(n),
            EvalQty::Percent(p) => Some(p / 100.0),
            _ => None,
        }
    };
    let norm = |v: f64| {
        if v.is_nan() {
            0.0
        } else if v.is_infinite() {
            if v.is_sign_positive() {
                f64::MAX
            } else {
                -f64::MAX
            }
        } else {
            v
        }
    };
    let sx = norm(parse_one(&items[0])?);
    let sy = if let Some(s) = items.get(1) {
        norm(parse_one(s)?)
    } else {
        sx
    };
    let sz_opt = if let Some(s) = items.get(2) {
        Some(norm(parse_one(s)?))
    } else {
        None
    };
    let txt = if let Some(sz) = sz_opt
        && sz != 1.0
    {
        format!(
            "{} {} {}",
            format_css_number(sx),
            format_css_number(sy),
            format_css_number(sz)
        )
    } else if sx == sy {
        format_css_number(sx)
    } else {
        format!("{} {}", format_css_number(sx), format_css_number(sy))
    };
    Some((
        Some((FixedFactor::from_f64(sx), FixedFactor::from_f64(sy))),
        txt,
    ))
}

pub(crate) fn eval_rotate(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<(Option<FixedDeg>, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned()));
    }
    if let Some(deg_f) = eval_angle_deg_f64(value, ctx, false) {
        return Some((
            Some(FixedDeg::from_f64_deg(deg_f)),
            format!("{}deg", format_css_number(deg_f)),
        ));
    }
    let CssValue::List {
        separator: ListSeparator::Space,
        items,
    } = value
    else {
        return None;
    };
    let format_axis_rot = |axis: &str, ang: &CssValue| -> Option<(Option<FixedDeg>, String)> {
        let lower = axis.to_ascii_lowercase();
        if !matches!(lower.as_str(), "x" | "y" | "z") {
            return None;
        }
        let deg_f = eval_angle_deg_f64(ang, ctx, false)?;
        let txt = if lower == "z" {
            format!("{}deg", format_css_number(deg_f))
        } else {
            format!("{lower} {}deg", format_css_number(deg_f))
        };
        Some((Some(FixedDeg::from_f64_deg(deg_f)), txt))
    };
    let format_vec_rot = |x: &CssValue,
                          y: &CssValue,
                          z: &CssValue,
                          ang: &CssValue|
     -> Option<(Option<FixedDeg>, String)> {
        let norm_axis = |v: f64| if v.is_nan() { 0.0 } else { v };
        let nx = norm_axis(eval_css_qty(x, ctx)?.to_number()?);
        let ny = norm_axis(eval_css_qty(y, ctx)?.to_number()?);
        let nz = norm_axis(eval_css_qty(z, ctx)?.to_number()?);
        let d = eval_angle_deg_f64(ang, ctx, false)?;
        let neg_d = if d == 0.0 { 0.0 } else { -d };
        let mut stored_deg = FixedDeg::from_f64_deg(d);
        let txt = if ny == 0.0 && nz == 0.0 && nx != 0.0 {
            format!(
                "x {}deg",
                format_css_number(if nx > 0.0 { d } else { neg_d })
            )
        } else if nx == 0.0 && nz == 0.0 && ny != 0.0 {
            format!(
                "y {}deg",
                format_css_number(if ny > 0.0 { d } else { neg_d })
            )
        } else if nx == 0.0 && ny == 0.0 && nz != 0.0 {
            let eff_d = if nz > 0.0 { d } else { neg_d };
            stored_deg = FixedDeg::from_f64_deg(eff_d);
            format!("{}deg", format_css_number(eff_d))
        } else {
            format!(
                "{} {} {} {}deg",
                format_css_number(nx),
                format_css_number(ny),
                format_css_number(nz),
                format_css_number(d)
            )
        };
        Some((Some(stored_deg), txt))
    };
    match items.as_slice() {
        [CssValue::Ident(axis), ang] | [ang, CssValue::Ident(axis)] => format_axis_rot(axis, ang),
        [a, b, c, d] => format_vec_rot(a, b, c, d).or_else(|| format_vec_rot(b, c, d, a)),
        _ => None,
    }
}

pub(crate) fn eval_transform_text(value: &CssValue, ctx: &CalcContext) -> String {
    super::resolve_format_fx::format_transform_list(value, ctx)
}

pub(crate) fn eval_transform_origin(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<(Option<(LengthPercentage, LengthPercentage)>, String)> {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::List { .. } | CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    let (xy_slice, z_opt) = match items.len() {
        1 | 2 => (items, None),
        3 => (&items[..2], Some(&items[2])),
        _ => return None,
    };
    let (x_val, y_val) = normalize_position_1_or_2(xy_slice)?;
    let (xv, xt) = eval_lp(&x_val, ctx, false)?;
    let (yv, yt) = eval_lp(&y_val, ctx, false)?;
    let txt = if let Some(z_item) = z_opt {
        let z_px = eval_length_px(z_item, ctx)?;
        if z_px.abs() >= 1e-9 {
            format!("{xt} {yt} {}", format_css_px(z_px))
        } else {
            format!("{xt} {yt}")
        }
    } else {
        format!("{xt} {yt}")
    };
    let stored = (txt != "50% 50%").then_some((xv, yv));
    Some((stored, txt))
}

pub(crate) fn eval_time_seconds(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
    allow_auto: bool,
) -> Option<(FixedMs, String)> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut first_ms = None;
    let mut parts = Vec::with_capacity(layers.len());
    for layer in layers {
        if allow_auto && matches!(layer, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
            if first_ms.is_none() {
                first_ms = Some(FixedMs::ZERO);
            }
            parts.push("auto".to_owned());
            continue;
        }
        let is_calc = matches!(layer, CssValue::Calc(_));
        let EvalQty::Ms(raw_ms) = eval_css_qty(layer, ctx)? else {
            return None;
        };
        let literal_non_finite = matches!(
            layer,
            CssValue::Dimension { value, .. } if !value.is_finite()
        );
        if !is_calc && (literal_non_finite || raw_ms.is_nan() || (non_negative && raw_ms < 0.0)) {
            return None;
        }
        let ms_f = if raw_ms.is_nan() || (non_negative && raw_ms < 0.0) {
            0.0
        } else {
            raw_ms
        };
        let ms = FixedMs::from_f64_ms(ms_f);
        if first_ms.is_none() {
            first_ms = Some(ms);
        }
        let secs = match layer {
            CssValue::Dimension {
                value,
                unit: Unit::S,
            } if value.is_finite() => {
                if non_negative && *value < 0.0 {
                    0.0
                } else {
                    *value
                }
            }
            _ => ms_f / 1000.0,
        };
        parts.push(format!("{}s", format_css_number(secs)));
    }
    Some((first_ms?, parts.join(", ")))
}

pub(crate) fn eval_content_value(
    value: &CssValue,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(
    String,
    super::computed::ContentVal,
    Option<CurrentColorTemplate>,
)> {
    use super::computed::ContentVal;
    if let CssValue::Ident(s) = value {
        let lower = s.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "none" | "normal" | "open-quote" | "close-quote" | "no-open-quote" | "no-close-quote"
        ) {
            let typed = if lower == "none" {
                ContentVal::None
            } else {
                ContentVal::Normal
            };
            return Some((lower, typed, None));
        }
        return None;
    }
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::List { .. } | CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if items.is_empty() {
        return None;
    }
    // 处理可选的 `/ <alt-text>` 分隔符（CSS Content 3）。
    let slash_pos = items.iter().position(|v| matches!(v, CssValue::Delim('/')));
    let (main_items, alt_items) = if let Some(pos) = slash_pos {
        if pos == 0 || pos + 1 >= items.len() {
            return None;
        }
        if items[pos + 1..]
            .iter()
            .any(|v| matches!(v, CssValue::Delim('/')))
        {
            return None;
        }
        (&items[..pos], Some(&items[pos + 1..]))
    } else {
        (items, None)
    };
    let extract_plain_text = |seq: &[CssValue]| -> Option<Arc<str>> {
        if !seq.iter().all(|item| matches!(item, CssValue::String(_))) {
            return None;
        }
        let mut combined = String::new();
        for item in seq {
            if let CssValue::String(s) = item {
                combined.push_str(s);
            }
        }
        Some(Arc::from(combined))
    };
    let format_content_seq = |seq: &[CssValue],
                              is_alt: bool|
     -> Option<(String, Option<Box<[CompiledContentItem]>>)> {
        if !is_alt && let Some(combined) = extract_plain_text(seq) {
            return Some((escape_css_string_literal(&combined), None));
        }
        let mut parts = Vec::with_capacity(seq.len());
        let mut tmpl_items = Vec::with_capacity(seq.len());
        let mut has_cc = false;
        for item in seq {
            match item {
                CssValue::String(s) => {
                    let lit = escape_css_string_literal(s);
                    tmpl_items.push(CompiledContentItem::Static(lit.clone().into_boxed_str()));
                    parts.push(lit);
                }
                CssValue::Ident(s)
                    if !is_alt
                        && matches!(
                            s.to_ascii_lowercase().as_str(),
                            "open-quote" | "close-quote" | "no-open-quote" | "no-close-quote"
                        ) =>
                {
                    let lower = s.to_ascii_lowercase();
                    tmpl_items.push(CompiledContentItem::Static(lower.clone().into_boxed_str()));
                    parts.push(lower);
                }
                CssValue::Function { name, args }
                    if matches!(name.to_ascii_lowercase().as_str(), "counter" | "counters") =>
                {
                    if !super::decl_validate::is_valid_counter_fn(item) {
                        return None;
                    }
                    let raw = format_counter_fn(name, args);
                    tmpl_items.push(CompiledContentItem::Static(raw.clone().into_boxed_str()));
                    parts.push(raw);
                }
                CssValue::Function { .. } if !is_alt => {
                    let (img, img_tmpl) = eval_single_image_fn(item, calc_ctx, color_ctx)?;
                    if let Some(t) = img_tmpl {
                        has_cc = true;
                        tmpl_items.push(CompiledContentItem::Image(t));
                    } else {
                        tmpl_items.push(CompiledContentItem::Static(img.clone().into_boxed_str()));
                    }
                    parts.push(img);
                }
                _ => return None,
            }
        }
        if parts.is_empty() {
            return None;
        }
        Some((
            parts.join(" "),
            has_cc.then(|| tmpl_items.into_boxed_slice()),
        ))
    };
    let (main_txt, main_tmpl) = format_content_seq(main_items, false)?;
    let typed = extract_plain_text(main_items).map_or(ContentVal::Normal, ContentVal::Text);
    if let Some(alt_seq) = alt_items {
        let (alt_txt, _) = format_content_seq(alt_seq, true)?;
        let tmpl = main_tmpl.map(|items| {
            CurrentColorTemplate::Compound(CompiledCompoundTemplate::new(
                CompiledCompoundKind::Content {
                    items,
                    alt_suffix: Some(alt_txt.clone().into_boxed_str()),
                },
            ))
        });
        Some((format!("{main_txt} / {alt_txt}"), typed, tmpl))
    } else {
        let tmpl = main_tmpl.map(|items| {
            CurrentColorTemplate::Compound(CompiledCompoundTemplate::new(
                CompiledCompoundKind::Content {
                    items,
                    alt_suffix: None,
                },
            ))
        });
        Some((main_txt, typed, tmpl))
    }
}

fn format_counter_fn(name: &str, args: &[CssValue]) -> String {
    let fn_lower = name.to_ascii_lowercase();
    let style_idx = if fn_lower == "counters" { 2 } else { 1 };
    let mut parts = Vec::with_capacity(args.len());
    for (idx, arg) in args.iter().enumerate() {
        if idx == 1
            && fn_lower == "counters"
            && let CssValue::String(sep) = arg
        {
            parts.push(escape_css_string_literal(sep));
            continue;
        }
        if idx == style_idx {
            if let Some(sym) = super::resolve_apply_fx::format_canonical_symbols_fn(arg) {
                parts.push(sym);
                continue;
            }
            if let Some(s) = super::value::extract_ident_text(arg) {
                let lower = s.to_ascii_lowercase();
                if lower == "decimal" {
                    continue;
                }
                if super::resolve_apply_fx::is_predefined_list_style_keyword(&lower) {
                    parts.push(lower);
                } else {
                    parts.push(zenui_css::at_rule::escape_css_ident(&s));
                }
                continue;
            }
        }
        parts.push(serialize_css_value_raw(arg));
    }
    format!("{fn_lower}({})", parts.join(", "))
}

fn is_css_generic_font_family(lower: &str) -> bool {
    matches!(
        lower,
        "serif"
            | "sans-serif"
            | "monospace"
            | "cursive"
            | "fantasy"
            | "system-ui"
            | "ui-serif"
            | "ui-sans-serif"
            | "ui-monospace"
            | "ui-rounded"
            | "math"
            | "emoji"
            | "fangsong"
    )
}

fn is_unquotable_font_family_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if s == "-" || s.starts_with("--") || first.is_ascii_digit() {
        return false;
    }
    if first == '-' && chars.next().is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || !c.is_ascii())
    {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    !is_css_generic_font_family(&lower)
        && !matches!(
            lower.as_str(),
            "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
        )
}

pub(crate) fn format_font_family(value: &CssValue) -> String {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    items
        .iter()
        .map(|item| match item {
            CssValue::String(s) => {
                if is_unquotable_font_family_ident(s) {
                    s.clone()
                } else {
                    escape_css_string_literal(s)
                }
            }
            CssValue::List {
                separator: ListSeparator::Space,
                items: parts,
            } if parts.len() > 1 => {
                let joined = parts
                    .iter()
                    .map(|p| {
                        super::value::extract_ident_text(p)
                            .map(std::borrow::Cow::into_owned)
                            .unwrap_or_else(|| serialize_css_value_raw(p))
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                escape_css_string_literal(&joined)
            }
            other => {
                if let Some(s) = super::value::extract_ident_text(other) {
                    let lower = s.to_ascii_lowercase();
                    if is_css_generic_font_family(&lower) {
                        return lower;
                    }
                    if is_unquotable_font_family_ident(&s) {
                        return s.into_owned();
                    }
                    return escape_css_string_literal(&s);
                }
                serialize_css_value_raw(other)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn format_will_change(value: &CssValue) -> String {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    items
        .iter()
        .map(|item| {
            if let Some(s) = super::value::extract_ident_text(item) {
                let lower = s.to_ascii_lowercase();
                if matches!(lower.as_str(), "auto" | "scroll-position" | "contents") {
                    return lower;
                }
                return zenui_css::at_rule::escape_css_ident(&s);
            }
            serialize_css_value_raw(item)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn format_transition_property(value: &CssValue) -> String {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    items
        .iter()
        .map(|item| {
            if let Some(s) = super::value::extract_ident_text(item) {
                let lower = s.to_ascii_lowercase();
                if matches!(lower.as_str(), "none" | "all")
                    || super::property::StandardProperty::from_css_name(&lower)
                        .is_some_and(|p| !p.is_rejected_in_full_cascade())
                {
                    return lower;
                }
                return zenui_css::at_rule::escape_css_ident(&s);
            }
            serialize_css_value_raw(item)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_reserved_keyframes_name_keyword(s: &str) -> bool {
    s.eq_ignore_ascii_case("none")
        || s.eq_ignore_ascii_case("initial")
        || s.eq_ignore_ascii_case("inherit")
        || s.eq_ignore_ascii_case("unset")
        || s.eq_ignore_ascii_case("revert")
        || s.eq_ignore_ascii_case("revert-layer")
        || s.eq_ignore_ascii_case("default")
}

pub(crate) fn format_animation_name(value: &CssValue) -> String {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    items
        .iter()
        .map(|item| match item {
            // CSS Animations 1 规定非保留关键字的 `<string>` 关键帧名须规范序列化为 `<ident>`；
            // 仅保留关键字（`none` / CSS 全局关键字 / `default`，ASCII 大小写无关）维持原大小写引号串。
            CssValue::String(s) => {
                if is_reserved_keyframes_name_keyword(s) {
                    super::resolve_custom::escape_css_string_literal(s)
                } else {
                    zenui_css::at_rule::escape_css_ident(s)
                }
            }
            other => match super::value::extract_ident_text(other) {
                Some(s) if s.eq_ignore_ascii_case("none") => "none".to_owned(),
                Some(s) => zenui_css::at_rule::escape_css_ident(&s),
                None => serialize_css_value_raw(other),
            },
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn eval_animation_iteration_count(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<String> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(layers.len());
    for layer in layers {
        if matches!(layer, CssValue::Ident(s) if s.eq_ignore_ascii_case("infinite")) {
            parts.push("infinite".to_owned());
            continue;
        }
        let is_calc = matches!(layer, CssValue::Calc(_));
        let n = eval_css_qty(layer, ctx)?.to_number()?;
        let clamped = if is_calc || (n.is_finite() && n >= 0.0) {
            css_clamp_non_neg_unbounded(n)
        } else {
            return None;
        };
        parts.push(format_css_number(clamped));
    }
    Some(parts.join(", "))
}

pub(crate) fn canonical_transform_fn_name(name: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "translatex" => Cow::Borrowed("translateX"),
        "translatey" => Cow::Borrowed("translateY"),
        "translatez" => Cow::Borrowed("translateZ"),
        "scalex" => Cow::Borrowed("scaleX"),
        "scaley" => Cow::Borrowed("scaleY"),
        "scalez" => Cow::Borrowed("scaleZ"),
        "rotatex" => Cow::Borrowed("rotateX"),
        "rotatey" => Cow::Borrowed("rotateY"),
        "rotatez" => Cow::Borrowed("rotateZ"),
        "skewx" => Cow::Borrowed("skewX"),
        "skewy" => Cow::Borrowed("skewY"),
        _ if name == lower => Cow::Borrowed(name),
        _ => Cow::Owned(lower),
    }
}

pub(crate) fn format_value_with_lengths(value: &CssValue, ctx: &CalcContext) -> String {
    match value {
        CssValue::Dimension { .. } | CssValue::Calc(_) => match eval_css_qty(value, ctx) {
            Some(EvalQty::Px(px)) => format_css_px(px),
            Some(EvalQty::Percent(p)) => format!("{}%", format_css_number(p)),
            Some(EvalQty::PxPercent { px, pct }) => format_px_percent_text(px, pct, false),
            Some(EvalQty::DeferredMath(node)) => node.to_css_string(),
            Some(EvalQty::Deg(d)) => format!("{}deg", format_css_number(clamp_css_angle_deg(d))),
            Some(EvalQty::Number(n)) => format_css_number(n),
            _ => serialize_css_value_raw(value),
        },
        CssValue::Percentage(p) => format!("{}%", format_css_number(*p)),
        CssValue::Number(n) => format_css_number(*n),
        CssValue::Function { name, args } => {
            let rendered: Vec<String> = args
                .iter()
                .map(|a| format_value_with_lengths(a, ctx))
                .collect();
            let canon_name = canonical_transform_fn_name(name);
            format!("{canon_name}({})", rendered.join(", "))
        }
        CssValue::List { separator, items } => {
            let sep = match separator {
                ListSeparator::Space => " ",
                ListSeparator::Comma => ", ",
            };
            items
                .iter()
                .map(|i| format_value_with_lengths(i, ctx))
                .collect::<Vec<_>>()
                .join(sep)
        }
        other => serialize_css_value_raw(other),
    }
}

/// 稀疏写入 `Effects` 的 `Option` 字段：当写入 `None` 且 `style.effects` 尚未分配时不触发堆分配。
pub(crate) fn set_eff_opt<T>(
    style: &mut ComputedStyle,
    val: Option<T>,
    set: impl FnOnce(&mut Effects, Option<T>),
) {
    if val.is_some() || style.effects.is_some() {
        set(effects_mut(style), val);
    }
}

/// 稀疏写入 `Effects` 的 `Option<Arc<str>>` 字段：等于 CSS 初始串时规范为 `None` 且避免无效堆分配。
pub(crate) fn set_eff_str(
    style: &mut ComputedStyle,
    txt: &str,
    default_txt: &str,
    set: impl FnOnce(&mut Effects, Option<Arc<str>>),
) {
    set_eff_opt(style, (txt != default_txt).then(|| Arc::from(txt)), set);
}

/// 稀疏写入 `Effects` 的值字段：当写入默认值且 `style.effects` 尚未分配时不触发堆分配。
pub(crate) fn set_eff_val<T: Default + PartialEq>(
    style: &mut ComputedStyle,
    val: T,
    set: impl FnOnce(&mut Effects, T),
) {
    if val != T::default() || style.effects.is_some() {
        set(effects_mut(style), val);
    }
}
