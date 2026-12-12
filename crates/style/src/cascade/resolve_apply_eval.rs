//! 标准长手属性的细粒度求值辅助与计算值规范格式化。

use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, css_clamp_f64, css_clamp_non_neg_unbounded, css_saturate_i32,
    eval_angle_deg, eval_css_qty, eval_length_px, format_css_number, format_css_px,
    format_length_percentage,
};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{
    AlignVal, AspectRatioVal, BorderStyleVal, BoxShadowLayer, ComputedLineHeight, ComputedStyle,
    Effects, FontVariantNumericFlags, LineHeightExact, TextDecorationLineFlags, TextShadowLayer,
};
use super::facts::Facts;
use super::property::StandardProperty;
pub(crate) use super::resolve_apply_bg::{
    eval_background_attachment_list, eval_background_box_list, eval_background_image,
    eval_background_repeat_list, eval_bg_position_axis, eval_blend_mode_list, eval_font_style,
    eval_object_position_value, eval_single_image_fn,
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
            Some((*n).clamp(f64::from(i32::MIN + 1), f64::from(i32::MAX)) as i32)
        }
        CssValue::Calc(_) => {
            let n = eval_css_qty(value, ctx)?.to_number()?;
            Some(css_saturate_i32(n))
        }
        _ => None,
    }
}

pub(crate) fn eval_lp(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
) -> Option<(LengthPercentage, String)> {
    let is_calc = matches!(value, CssValue::Calc(_));
    let q = eval_css_qty(value, ctx)?;
    let make_pct_lp = |pct: f64| -> (LengthPercentage, String) {
        let max_pct = f64::from(f32::MAX);
        let v = if pct.is_nan() {
            0.0
        } else if non_negative {
            pct.clamp(0.0, max_pct)
        } else {
            pct.clamp(-max_pct, max_pct)
        };
        let lp = if v.abs() > 214_748.0 {
            MathLengthId::try_intern(DeferredMathNode::PercentExact(MathF64::from_f64(v)))
                .map(LengthPercentage::Math)
                .unwrap_or_else(|| LengthPercentage::Percent(FixedPercent::from_f64_percent(v)))
        } else {
            LengthPercentage::Percent(FixedPercent::from_f64_percent(v))
        };
        (lp, format!("{}%", format_css_number(v)))
    };
    match q {
        EvalQty::Px(px) => {
            if non_negative && px < 0.0 && !is_calc {
                return None;
            }
            let v = if non_negative { px.max(0.0) } else { px };
            let lp = LengthPercentage::Px(FixedPx::from_f64_px(v));
            Some((lp, format_css_px(v)))
        }
        EvalQty::Number(0.0) if !is_calc => {
            Some((LengthPercentage::Px(FixedPx::ZERO), "0px".to_owned()))
        }
        EvalQty::Percent(pct) => {
            if non_negative && pct < 0.0 && !is_calc {
                return None;
            }
            Some(make_pct_lp(pct))
        }
        EvalQty::PxPercent { px, pct } => {
            if !px.is_nan() && px.abs() < 1e-9 {
                return Some(make_pct_lp(pct));
            }
            if non_negative && (px < 0.0 || pct < 0.0) {
                let linear = DeferredMathNode::Linear {
                    percent: FixedPercent::from_f64_percent(pct),
                    px: FixedPx::from_f64_px(px),
                };
                let clamped = DeferredMathNode::ClampNonNegative(Box::new(linear));
                let lp = MathLengthId::try_intern(clamped)
                    .map(LengthPercentage::Math)
                    .unwrap_or_else(|| q.to_length_percentage().unwrap_or_default());
                return Some((lp, format_length_percentage(lp)));
            }
            let lp = q.to_length_percentage()?;
            Some((lp, format_length_percentage(lp)))
        }
        EvalQty::DeferredMath(node) => {
            let final_node = if non_negative {
                DeferredMathNode::ClampNonNegative(Box::new(node))
            } else {
                node
            };
            let lp = MathLengthId::try_intern(final_node).map(LengthPercentage::Math)?;
            Some((lp, format_length_percentage(lp)))
        }
        _ => None,
    }
}

pub(crate) fn eval_lp_or_auto(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
) -> Option<(LengthPercentageOrAuto, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
        return Some((LengthPercentageOrAuto::Auto, "auto".to_owned()));
    }
    let (lp, txt) = eval_lp(value, ctx, non_negative)?;
    Some((LengthPercentageOrAuto::Value(lp), txt))
}

pub(crate) fn eval_size(
    value: &CssValue,
    ctx: &CalcContext,
    is_max: bool,
) -> Option<(SizeValue, String)> {
    if let CssValue::Ident(s) = value {
        let lower = s.to_ascii_lowercase();
        return match lower.as_str() {
            "auto" if !is_max => Some((SizeValue::Auto, lower)),
            "none" if is_max => Some((SizeValue::None, lower)),
            "min-content" => Some((SizeValue::MinContent, lower)),
            "max-content" => Some((SizeValue::MaxContent, lower)),
            "fit-content" => Some((SizeValue::FitContent, lower)),
            _ => None,
        };
    }
    let (lp, txt) = eval_lp(value, ctx, true)?;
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
    let auto_count = items
        .iter()
        .filter(|i| matches!(i, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")))
        .count();
    if auto_count > 1 {
        return None;
    }
    let has_auto = auto_count == 1;
    let rest: Vec<&CssValue> = items
        .iter()
        .filter(|i| !matches!(i, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")))
        .collect();

    let (n, d) = match rest.as_slice() {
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
            (*numerator, *denominator)
        }
        [a, CssValue::Delim('/'), b] => {
            let eval_part = |v: &CssValue| -> Option<f64> {
                let is_calc = matches!(v, CssValue::Calc(_));
                let val = eval_css_qty(v, ctx)?.to_number()?;
                if is_calc {
                    Some(css_clamp_non_neg_unbounded(val))
                } else if val.is_finite() && val >= 0.0 {
                    Some(val)
                } else {
                    None
                }
            };
            (eval_part(a)?, eval_part(b)?)
        }
        [single] => {
            let is_calc = matches!(single, CssValue::Calc(_));
            let val = eval_css_qty(single, ctx)?.to_number()?;
            let n = if is_calc {
                css_clamp_non_neg_unbounded(val)
            } else if val.is_finite() && val >= 0.0 {
                val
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

pub(crate) fn eval_border_width(value: &CssValue, ctx: &CalcContext) -> Option<(FixedPx, String)> {
    if let CssValue::Ident(s) = value {
        let px = match s.to_ascii_lowercase().as_str() {
            "thin" => 1.0,
            "medium" => 3.0,
            "thick" => 5.0,
            _ => return None,
        };
        return Some((FixedPx::from_f64_px(px), format_css_px(px)));
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    let px = eval_length_px(value, ctx)?;
    if px < 0.0 && !is_calc {
        return None;
    }
    let clamped = px.max(0.0);
    Some((FixedPx::from_f64_px(clamped), format_css_px(clamped)))
}

pub(crate) fn eval_border_style(
    value: &CssValue,
    allow_auto: bool,
) -> Option<(BorderStyleVal, String)> {
    let CssValue::Ident(s) = value else {
        return None;
    };
    let lower = s.to_ascii_lowercase();
    let v = match lower.as_str() {
        "none" => BorderStyleVal::None,
        "hidden" => BorderStyleVal::Hidden,
        "solid" => BorderStyleVal::Solid,
        "dashed" => BorderStyleVal::Dashed,
        "dotted" => BorderStyleVal::Dotted,
        "double" => BorderStyleVal::Double,
        "groove" => BorderStyleVal::Groove,
        "ridge" => BorderStyleVal::Ridge,
        "inset" => BorderStyleVal::Inset,
        "outset" => BorderStyleVal::Outset,
        "auto" if allow_auto => BorderStyleVal::Auto,
        _ => return None,
    };
    Some((v, lower))
}

/// 单一真源对齐属性解析器（供 `decl_validate`、`place-*` 简写与 `resolve_apply` 共同复用）。
pub(crate) fn eval_align_for_prop(
    prop: StandardProperty,
    value: &CssValue,
) -> Option<(AlignVal, String)> {
    use StandardProperty as P;
    let (allow_auto, allow_self_pos, allow_space, allow_lr, allow_legacy, allow_baseline) =
        match prop {
            P::AlignContent => (false, false, true, false, false, true),
            P::JustifyContent => (false, false, true, true, false, false),
            P::AlignItems => (false, true, false, false, false, true),
            P::JustifyItems => (false, true, false, true, true, true),
            P::AlignSelf => (true, true, false, false, false, true),
            P::JustifySelf => (true, true, false, true, false, true),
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
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut parts: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        parts.push(s.to_ascii_lowercase());
    }
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    if allow_legacy {
        match refs.as_slice() {
            ["legacy"] => return Some((AlignVal::Normal, "legacy".to_owned())),
            ["legacy", dir @ ("left" | "right" | "center")]
            | [dir @ ("left" | "right" | "center"), "legacy"] => {
                let v = match *dir {
                    "left" => AlignVal::Left,
                    "right" => AlignVal::Right,
                    _ => AlignVal::Center,
                };
                return Some((v, format!("legacy {dir}")));
            }
            _ => {}
        }
    }
    let raw = refs.join(" ");
    let mut has_overflow_mod = false;
    let tail: &[&str] = if matches!(refs.first(), Some(&"safe" | &"unsafe")) {
        if refs.len() != 2 {
            return None;
        }
        has_overflow_mod = true;
        &refs[1..]
    } else {
        refs.as_slice()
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
        ["flex-start"] => AlignVal::FlexStart,
        ["flex-end"] => AlignVal::FlexEnd,
        ["left"] if allow_lr => AlignVal::Left,
        ["right"] if allow_lr => AlignVal::Right,
        ["baseline"] if allow_baseline && !has_overflow_mod => AlignVal::Baseline,
        ["first", "baseline"] if allow_baseline && !has_overflow_mod => AlignVal::FirstBaseline,
        ["last", "baseline"] if allow_baseline && !has_overflow_mod => AlignVal::LastBaseline,
        ["space-between"] if allow_space && !has_overflow_mod => AlignVal::SpaceBetween,
        ["space-around"] if allow_space && !has_overflow_mod => AlignVal::SpaceAround,
        ["space-evenly"] if allow_space && !has_overflow_mod => AlignVal::SpaceEvenly,
        _ => return None,
    };
    Some((val, raw))
}

pub(crate) fn eval_font_size(value: &CssValue, ctx: &CalcContext) -> Option<(FixedPx, String)> {
    if let CssValue::Ident(s) = value {
        let base = match s.to_ascii_lowercase().as_str() {
            "xx-small" => 9.0,
            "x-small" => 10.0,
            "small" => 13.0,
            "medium" => 16.0,
            "large" => 18.0,
            "x-large" => 24.0,
            "xx-large" => 32.0,
            "xxx-large" => 48.0,
            "smaller" => {
                return Some((
                    FixedPx::from_f64_px(ctx.elem_font_size_px / 1.2),
                    format_css_px(ctx.elem_font_size_px / 1.2),
                ));
            }
            "larger" => {
                return Some((
                    FixedPx::from_f64_px(ctx.elem_font_size_px * 1.2),
                    format_css_px(ctx.elem_font_size_px * 1.2),
                ));
            }
            _ => return None,
        };
        let scaled = base * ctx.text_scale;
        return Some((FixedPx::from_f64_px(scaled), format_css_px(scaled)));
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    match eval_css_qty(value, ctx)? {
        EvalQty::Px(px) => {
            if px < 0.0 && !is_calc {
                return None;
            }
            let clamped = px.max(0.0);
            Some((FixedPx::from_f64_px(clamped), format_css_px(clamped)))
        }
        EvalQty::Percent(pct) => {
            if pct < 0.0 && !is_calc {
                return None;
            }
            let clamped = (ctx.elem_font_size_px * (pct.max(0.0) / 100.0)).max(0.0);
            Some((FixedPx::from_f64_px(clamped), format_css_px(clamped)))
        }
        EvalQty::Number(0.0) if !is_calc => Some((FixedPx::ZERO, "0px".to_owned())),
        _ => None,
    }
}

pub(crate) fn eval_font_weight(
    value: &CssValue,
    ctx: &CalcContext,
    parent_weight: u16,
) -> Option<u16> {
    if let CssValue::Ident(s) = value {
        return match s.to_ascii_lowercase().as_str() {
            "normal" => Some(400),
            "bold" => Some(700),
            "bolder" => Some(if parent_weight < 350 {
                400
            } else if parent_weight < 550 {
                700
            } else {
                parent_weight.max(900)
            }),
            "lighter" => Some(if parent_weight < 550 {
                parent_weight.min(100)
            } else if parent_weight < 750 {
                400
            } else {
                700
            }),
            _ => None,
        };
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    let n = eval_css_qty(value, ctx)?.to_number()?;
    if !is_calc && (!n.is_finite() || !(1.0..=1000.0).contains(&n)) {
        return None;
    }
    Some(css_clamp_f64(n, 1.0, 1000.0).round() as u16)
}

pub(crate) fn eval_font_variant_numeric(
    value: &CssValue,
) -> Option<(FontVariantNumericFlags, String)> {
    let mut flags = FontVariantNumericFlags::NORMAL;
    let mut parts = Vec::new();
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
        parts.push(lower);
    }
    Some((flags, parts.join(" ")))
}

pub(crate) fn eval_line_height(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<(ComputedLineHeight, Option<LineHeightExact>, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal")) {
        return Some((ComputedLineHeight::Normal, None, "normal".to_owned()));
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
            let used_px = (clamped * ctx.elem_font_size_px).min(f64::from(f32::MAX));
            let exact = Some(LineHeightExact::Number(MathF64::from_f64(clamped)));
            Some((
                ComputedLineHeight::Number(FixedFactor::from_f64(clamped)),
                exact,
                format!("{}px", format_css_number(used_px)),
            ))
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
            Some((
                ComputedLineHeight::Px(FixedPx::from_f64_px(clamped)),
                None,
                format_css_px(clamped),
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
            Some((
                ComputedLineHeight::Px(FixedPx::from_f64_px(px)),
                exact,
                format!("{}px", format_css_number(px)),
            ))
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
    let mut parts = Vec::new();
    let (mut seen_u, mut seen_o, mut seen_lt, mut seen_b) = (false, false, false, false);
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "none" if items.len() == 1 => {
                return Some((TextDecorationLineFlags::NONE, "none".to_owned()));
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
        parts.push(lower);
    }
    Some((flags, parts.join(" ")))
}

pub(crate) fn eval_box_shadow(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(Option<Arc<[BoxShadowLayer]>>, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned()));
    }
    let raw_layers = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut layers = Vec::with_capacity(raw_layers.len());
    let mut texts = Vec::with_capacity(raw_layers.len());
    for layer in raw_layers {
        let tokens = match layer {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        let mut inset = false;
        let mut lengths: Vec<(f64, bool)> = Vec::new();
        let mut color = None;
        let mut len_ended = false;
        for tok in tokens {
            if matches!(tok, CssValue::Ident(s) if s.eq_ignore_ascii_case("inset")) {
                if inset {
                    return None;
                }
                inset = true;
                if !lengths.is_empty() {
                    len_ended = true;
                }
            } else if let Some(px) = eval_length_px(tok, ctx) {
                if len_ended {
                    return None;
                }
                lengths.push((px, matches!(tok, CssValue::Calc(_))));
            } else if color.is_none()
                && let Some(c) = eval_css_color(tok, color_ctx)
            {
                color = Some(c);
                if !lengths.is_empty() {
                    len_ended = true;
                }
            } else {
                return None;
            }
        }
        if lengths.len() < 2 || lengths.len() > 4 {
            return None;
        }
        let ox = lengths[0].0;
        let oy = lengths[1].0;
        let (blur_raw, blur_is_calc) = lengths.get(2).copied().unwrap_or((0.0, false));
        let spread = lengths.get(3).map_or(0.0, |(v, _)| *v);
        if blur_raw < 0.0 && !blur_is_calc {
            return None;
        }
        let blur = blur_raw.max(0.0);
        let resolved_color = color.unwrap_or(color_ctx.current_color);
        layers.push(BoxShadowLayer {
            inset,
            offset_x: FixedPx::from_f64_px(ox),
            offset_y: FixedPx::from_f64_px(oy),
            blur_radius: FixedPx::from_f64_px(blur),
            spread_radius: FixedPx::from_f64_px(spread),
            color: resolved_color.to_rgba8(),
        });
        let mut s = format!(
            "{} {} {} {} {}",
            resolved_color.to_css_string(),
            format_css_px(ox),
            format_css_px(oy),
            format_css_px(blur),
            format_css_px(spread)
        );
        if inset {
            s.push_str(" inset");
        }
        texts.push(s);
    }
    Some((Some(Arc::from(layers)), texts.join(", ")))
}

pub(crate) fn eval_text_shadow(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(Option<Arc<[TextShadowLayer]>>, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned()));
    }
    let raw_layers = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut layers = Vec::with_capacity(raw_layers.len());
    let mut texts = Vec::with_capacity(raw_layers.len());
    for layer in raw_layers {
        let tokens = match layer {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        let mut lengths: Vec<(f64, bool)> = Vec::new();
        let mut color = None;
        let mut len_ended = false;
        for tok in tokens {
            if let Some(px) = eval_length_px(tok, ctx) {
                if len_ended {
                    return None;
                }
                lengths.push((px, matches!(tok, CssValue::Calc(_))));
            } else if color.is_none()
                && let Some(c) = eval_css_color(tok, color_ctx)
            {
                color = Some(c);
                if !lengths.is_empty() {
                    len_ended = true;
                }
            } else {
                return None;
            }
        }
        if lengths.len() < 2 || lengths.len() > 3 {
            return None;
        }
        let ox = lengths[0].0;
        let oy = lengths[1].0;
        let (blur_raw, blur_is_calc) = lengths.get(2).copied().unwrap_or((0.0, false));
        if blur_raw < 0.0 && !blur_is_calc {
            return None;
        }
        let blur = blur_raw.max(0.0);
        let resolved_color = color.unwrap_or(color_ctx.current_color);
        layers.push(TextShadowLayer {
            offset_x: FixedPx::from_f64_px(ox),
            offset_y: FixedPx::from_f64_px(oy),
            blur_radius: FixedPx::from_f64_px(blur),
            color: resolved_color.to_rgba8(),
        });
        texts.push(format!(
            "{} {} {} {}",
            resolved_color.to_css_string(),
            format_css_px(ox),
            format_css_px(oy),
            format_css_px(blur)
        ));
    }
    Some((Some(Arc::from(layers)), texts.join(", ")))
}

pub(crate) fn eval_filter_list(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some("none".to_owned());
    }
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut out = Vec::new();
    for item in items {
        let CssValue::Function { name, args } = item else {
            return None;
        };
        let lower = name.to_ascii_lowercase();
        let empty_args = args.is_empty() || matches!(args.as_slice(), [CssValue::Empty]);
        let formatted = match lower.as_str() {
            "blur" => {
                if empty_args {
                    "blur(0px)".to_owned()
                } else if args.len() == 1 {
                    let arg = &args[0];
                    let is_calc = matches!(arg, CssValue::Calc(_));
                    let px = eval_length_px(arg, ctx)?;
                    if px < 0.0 && !is_calc {
                        return None;
                    }
                    format!("blur({})", format_css_px(px.max(0.0)))
                } else {
                    return None;
                }
            }
            "brightness" | "contrast" | "grayscale" | "invert" | "opacity" | "saturate"
            | "sepia" => {
                if empty_args {
                    format!("{lower}(1)")
                } else if args.len() == 1 {
                    let arg = &args[0];
                    let is_calc = matches!(arg, CssValue::Calc(_));
                    let num = match eval_css_qty(arg, ctx)? {
                        EvalQty::Number(n) => n,
                        EvalQty::Percent(p) => p / 100.0,
                        _ => return None,
                    };
                    if num < 0.0 && !is_calc {
                        return None;
                    }
                    let clamped =
                        if matches!(lower.as_str(), "grayscale" | "invert" | "opacity" | "sepia") {
                            css_clamp_f64(num, 0.0, 1.0)
                        } else if num.is_nan() || num <= 0.0 {
                            0.0
                        } else {
                            num
                        };
                    format!("{lower}({})", format_css_number(clamped))
                } else {
                    return None;
                }
            }
            "hue-rotate" => {
                if empty_args {
                    "hue-rotate(0deg)".to_owned()
                } else if args.len() == 1 {
                    let arg = &args[0];
                    let deg = eval_angle_deg(arg, ctx, true)?.to_f64_deg();
                    format!("hue-rotate({}deg)", format_css_number(deg))
                } else {
                    return None;
                }
            }
            "drop-shadow" => {
                if args.len() != 1 {
                    return None;
                }
                let tokens = match &args[0] {
                    CssValue::List {
                        separator: ListSeparator::Space,
                        items,
                    } => items.as_slice(),
                    other => std::slice::from_ref(other),
                };
                let mut lengths: Vec<(f64, bool)> = Vec::new();
                let mut color = None;
                let mut len_ended = false;
                for tok in tokens {
                    if let Some(px) = eval_length_px(tok, ctx) {
                        if len_ended {
                            return None;
                        }
                        lengths.push((px, matches!(tok, CssValue::Calc(_))));
                    } else if color.is_none()
                        && let Some(c) = eval_css_color(tok, color_ctx)
                    {
                        color = Some(c);
                        if !lengths.is_empty() {
                            len_ended = true;
                        }
                    } else {
                        return None;
                    }
                }
                if lengths.len() < 2 || lengths.len() > 3 {
                    return None;
                }
                let col = color.unwrap_or(color_ctx.current_color);
                let (blur_raw, blur_is_calc) = lengths.get(2).copied().unwrap_or((0.0, false));
                if blur_raw < 0.0 && !blur_is_calc {
                    return None;
                }
                format!(
                    "drop-shadow({} {} {} {})",
                    col.to_css_string(),
                    format_css_px(lengths[0].0),
                    format_css_px(lengths[1].0),
                    format_css_px(blur_raw.max(0.0))
                )
            }
            "url" if args.len() == 1 => serialize_css_value_raw(item),
            _ => return None,
        };
        out.push(formatted);
    }
    if out.is_empty() {
        Some("none".to_owned())
    } else {
        Some(out.join(" "))
    }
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
    if let Some(deg) = eval_angle_deg(value, ctx, false) {
        return Some((
            Some(deg),
            format!("{}deg", format_css_number(deg.to_f64_deg())),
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
        let deg = eval_angle_deg(ang, ctx, false)?;
        let txt = if lower == "z" {
            format!("{}deg", format_css_number(deg.to_f64_deg()))
        } else {
            format!("{lower} {}deg", format_css_number(deg.to_f64_deg()))
        };
        Some((Some(deg), txt))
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
        let deg = eval_angle_deg(ang, ctx, false)?;
        let d = deg.to_f64_deg();
        let neg_d = if d == 0.0 { 0.0 } else { -d };
        let mut stored_deg = deg;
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
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return "none".to_owned();
    }
    format_value_with_lengths(value, ctx)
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
    Some((Some((xv, yv)), txt))
}

pub(crate) fn eval_time_seconds(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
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
        let is_calc = matches!(layer, CssValue::Calc(_));
        let EvalQty::Ms(raw_ms) = eval_css_qty(layer, ctx)? else {
            return None;
        };
        if !is_calc && (!raw_ms.is_finite() || (non_negative && raw_ms < 0.0)) {
            return None;
        }
        let ms_f = if non_negative {
            css_clamp_non_neg_unbounded(raw_ms)
        } else if raw_ms.is_nan() {
            0.0
        } else {
            raw_ms
        };
        let ms = FixedMs::from_f64_ms(ms_f);
        if first_ms.is_none() {
            first_ms = Some(ms);
        }
        let secs = f64::from(ms.millis()) / 1000.0;
        parts.push(format!("{}s", format_css_number(secs)));
    }
    Some((first_ms?, parts.join(", ")))
}

fn eval_attr_fn_raw(args: &[CssValue], facts: &Facts) -> Option<String> {
    if args.is_empty() || args.len() > 2 {
        return None;
    }
    let attr_name = match &args[0] {
        CssValue::Ident(s) => s.as_str(),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => match items.as_slice() {
            [CssValue::Ident(name), CssValue::Ident(ty)] if ty.eq_ignore_ascii_case("string") => {
                name.as_str()
            }
            _ => return None,
        },
        _ => return None,
    };
    if let Some(val) = facts.subject().and_then(|n| n.attr(attr_name)) {
        return Some(val.to_owned());
    }
    if let Some(fb) = args.get(1) {
        return match fb {
            CssValue::String(s) => Some(s.clone()),
            CssValue::Empty => Some(String::new()),
            _ => None,
        };
    }
    Some(String::new())
}

pub(crate) fn eval_content_value(
    value: &CssValue,
    facts: &Facts,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if let CssValue::Ident(s) = value {
        let lower = s.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "none" | "normal" | "open-quote" | "close-quote" | "no-open-quote" | "no-close-quote"
        ) {
            return Some(lower);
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
    let format_content_seq = |seq: &[CssValue]| -> Option<String> {
        let all_string_or_attr = seq.iter().all(|item| {
            matches!(item, CssValue::String(_))
                || matches!(item, CssValue::Function { name, .. } if name.eq_ignore_ascii_case("attr"))
        });
        if all_string_or_attr {
            let mut combined = String::new();
            for item in seq {
                match item {
                    CssValue::String(s) => combined.push_str(s),
                    CssValue::Function { name, args } if name.eq_ignore_ascii_case("attr") => {
                        combined.push_str(&eval_attr_fn_raw(args, facts)?);
                    }
                    _ => return None,
                }
            }
            return Some(escape_css_string_literal(&combined));
        }
        let mut parts = Vec::with_capacity(seq.len());
        for item in seq {
            match item {
                CssValue::String(s) => parts.push(escape_css_string_literal(s)),
                CssValue::Ident(s)
                    if matches!(
                        s.to_ascii_lowercase().as_str(),
                        "open-quote" | "close-quote" | "no-open-quote" | "no-close-quote"
                    ) =>
                {
                    parts.push(s.to_ascii_lowercase());
                }
                CssValue::Function { name, args } if name.eq_ignore_ascii_case("attr") => {
                    parts.push(escape_css_string_literal(&eval_attr_fn_raw(args, facts)?));
                }
                CssValue::Function { name, .. }
                    if matches!(name.to_ascii_lowercase().as_str(), "counter" | "counters") =>
                {
                    parts.push(serialize_css_value_raw(item));
                }
                CssValue::Function { .. } => {
                    parts.push(eval_single_image_fn(item, calc_ctx, color_ctx)?);
                }
                _ => return None,
            }
        }
        Some(parts.join(" "))
    };
    let main_txt = format_content_seq(main_items)?;
    if let Some(alt_seq) = alt_items {
        let alt_txt = format_content_seq(alt_seq)?;
        Some(format!("{main_txt} / {alt_txt}"))
    } else {
        Some(main_txt)
    }
}

pub(crate) fn eval_scroll_snap_type(value: &CssValue) -> String {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut parts = Vec::new();
    for item in items {
        let s = serialize_css_value_raw(item).to_ascii_lowercase();
        // `proximity` 是 scroll-snap-type 的默认严格度，浏览器序列化省略它。
        if s == "proximity" && !parts.is_empty() {
            continue;
        }
        parts.push(s);
    }
    parts.join(" ")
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
        .map(serialize_css_value_raw)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn format_comma_ident_list(value: &CssValue) -> String {
    match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items
            .iter()
            .map(serialize_css_value_raw)
            .collect::<Vec<_>>()
            .join(", "),
        other => serialize_css_value_raw(other),
    }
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
        let clamped = if is_calc {
            css_clamp_non_neg_unbounded(n)
        } else if n.is_finite() && n >= 0.0 {
            n
        } else {
            return None;
        };
        parts.push(format_css_number(clamped));
    }
    Some(parts.join(", "))
}

fn canonical_transform_fn_name(name: &str) -> &str {
    match name.to_ascii_lowercase().as_str() {
        "translatex" => "translateX",
        "translatey" => "translateY",
        "translatez" => "translateZ",
        "scalex" => "scaleX",
        "scaley" => "scaleY",
        "scalez" => "scaleZ",
        "rotatex" => "rotateX",
        "rotatey" => "rotateY",
        "rotatez" => "rotateZ",
        "skewx" => "skewX",
        "skewy" => "skewY",
        _ => name,
    }
}

pub(crate) fn format_value_with_lengths(value: &CssValue, ctx: &CalcContext) -> String {
    match value {
        CssValue::Dimension { .. } | CssValue::Calc(_) => match eval_css_qty(value, ctx) {
            Some(EvalQty::Px(px)) => format_css_px(px),
            Some(EvalQty::Percent(p)) => format!("{}%", format_css_number(p)),
            Some(EvalQty::PxPercent { px, pct }) => {
                if px.abs() < 1e-9 {
                    format!("{}%", format_css_number(pct))
                } else {
                    format_length_percentage(LengthPercentage::Calc {
                        percent: FixedPercent::from_f64_percent(pct),
                        px: FixedPx::from_f64_px(px),
                    })
                }
            }
            Some(EvalQty::DeferredMath(node)) => node.to_css_string(),
            Some(EvalQty::Deg(d)) => format!("{}deg", format_css_number(d)),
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
