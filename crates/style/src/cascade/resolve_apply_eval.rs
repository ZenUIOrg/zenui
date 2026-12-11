//! 标准长手属性的细粒度求值辅助与计算值规范格式化。

use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator, Unit};

use super::calc_eval::{
    CalcContext, EvalQty, css_round_to_i32, eval_css_qty, format_css_number, format_css_px,
    format_length_percentage,
};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{
    AlignVal, AspectRatioVal, BorderStyleVal, BoxShadowLayer, ComputedLineHeight, ComputedStyle,
    Effects, FontVariantNumericFlags, TextDecorationLineFlags, TextShadowLayer,
};
use super::facts::Facts;
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::serialize_css_value_raw;
use super::types::{
    FixedDeg, FixedFactor, FixedMs, FixedPercent, FixedPx, LengthPercentage,
    LengthPercentageOrAuto, SizeValue,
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
            css_round_to_i32(n)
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
    match q {
        EvalQty::Px(px) => {
            if non_negative && px < 0.0 && !is_calc {
                return None;
            }
            let v = if non_negative { px.max(0.0) } else { px };
            let lp = LengthPercentage::Px(FixedPx::from_f64_px(v));
            Some((lp, format_css_px(v)))
        }
        EvalQty::Number(0.0) => Some((LengthPercentage::Px(FixedPx::ZERO), "0px".to_owned())),
        EvalQty::Percent(pct) => {
            if non_negative && pct < 0.0 && !is_calc {
                return None;
            }
            let v = if non_negative { pct.max(0.0) } else { pct };
            let lp = LengthPercentage::Percent(FixedPercent::from_f64_percent(v));
            Some((lp, format!("{}%", format_css_number(v))))
        }
        EvalQty::PxPercent { .. } | EvalQty::DeferredMath(_) => {
            let lp = q.to_length_percentage()?;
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
    allow_none: bool,
) -> Option<(SizeValue, String)> {
    if let CssValue::Ident(s) = value {
        let lower = s.to_ascii_lowercase();
        return match lower.as_str() {
            "auto" => Some((SizeValue::Auto, lower)),
            "none" if allow_none => Some((SizeValue::None, lower)),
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
    match value {
        CssValue::Ratio {
            numerator,
            denominator,
        } if *numerator > 0.0 && *denominator > 0.0 => Some((
            AspectRatioVal::Ratio(
                FixedFactor::from_f64(*numerator),
                FixedFactor::from_f64(*denominator),
            ),
            format!(
                "{} / {}",
                format_css_number(*numerator),
                format_css_number(*denominator)
            ),
        )),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } if items.len() == 3 && matches!(items[1], CssValue::Delim('/')) => {
            let n = eval_css_qty(&items[0], ctx)?.to_number()?;
            let d = eval_css_qty(&items[2], ctx)?.to_number()?;
            if n <= 0.0 || d <= 0.0 {
                return None;
            }
            Some((
                AspectRatioVal::Ratio(FixedFactor::from_f64(n), FixedFactor::from_f64(d)),
                format!("{} / {}", format_css_number(n), format_css_number(d)),
            ))
        }
        _ => {
            let n = eval_css_qty(value, ctx)?.to_number()?;
            if n <= 0.0 {
                return None;
            }
            Some((
                AspectRatioVal::Ratio(FixedFactor::from_f64(n), FixedFactor::ONE),
                format!("{} / 1", format_css_number(n)),
            ))
        }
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
    let px = eval_css_qty(value, ctx)?.to_px()?;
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

pub(crate) fn eval_align(
    value: &CssValue,
    allow_auto: bool,
    allow_self_pos: bool,
    allow_space: bool,
    allow_lr: bool,
) -> Option<(AlignVal, String)> {
    let raw = serialize_css_value_raw(value).to_ascii_lowercase();
    let mut parts: Vec<&str> = raw.split_ascii_whitespace().collect();
    if parts.is_empty() {
        return None;
    }
    // 处理可选溢出对齐前缀 `safe` / `unsafe` 与 `justify-items` 的 `legacy` 修饰符。
    let mut has_overflow_mod = false;
    if matches!(parts[0], "safe" | "unsafe") {
        if parts.len() != 2 {
            return None;
        }
        has_overflow_mod = true;
        parts.remove(0);
    } else if parts[0] == "legacy" && allow_lr && allow_self_pos && !allow_auto {
        if parts.len() == 1 {
            return Some((AlignVal::Normal, raw));
        }
        if parts.len() == 2 && matches!(parts[1], "left" | "right" | "center") {
            let v = match parts[1] {
                "left" => AlignVal::Left,
                "right" => AlignVal::Right,
                _ => AlignVal::Center,
            };
            return Some((v, raw));
        }
        return None;
    }
    let val = match parts.as_slice() {
        ["normal"] if !has_overflow_mod => AlignVal::Normal,
        ["auto"] if allow_auto && !has_overflow_mod => AlignVal::Auto,
        ["stretch"] if !has_overflow_mod => AlignVal::Stretch,
        ["center"] => AlignVal::Center,
        ["start" | "flow-start"] => AlignVal::Start,
        ["end" | "flow-end"] => AlignVal::End,
        ["self-start"] if allow_self_pos => AlignVal::SelfStart,
        ["self-end"] if allow_self_pos => AlignVal::SelfEnd,
        ["flex-start"] => AlignVal::FlexStart,
        ["flex-end"] => AlignVal::FlexEnd,
        ["left"] if allow_lr => AlignVal::Left,
        ["right"] if allow_lr => AlignVal::Right,
        ["baseline"] if !has_overflow_mod => AlignVal::Baseline,
        ["first", "baseline"] if !has_overflow_mod => AlignVal::FirstBaseline,
        ["last", "baseline"] if !has_overflow_mod => AlignVal::LastBaseline,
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
        EvalQty::Number(0.0) => Some((FixedPx::ZERO, "0px".to_owned())),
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
                900
            }),
            "lighter" => Some(if parent_weight < 550 {
                100
            } else if parent_weight < 750 {
                400
            } else {
                700
            }),
            _ => None,
        };
    }
    let n = eval_css_qty(value, ctx)?.to_number()?;
    if !(1.0..=1000.0).contains(&n) {
        return None;
    }
    Some(n.round() as u16)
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
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "ordinal" => flags = flags.union(FontVariantNumericFlags::ORDINAL),
            "slashed-zero" => flags = flags.union(FontVariantNumericFlags::SLASHED_ZERO),
            "lining-nums" => flags = flags.union(FontVariantNumericFlags::LINING_NUMS),
            "oldstyle-nums" => flags = flags.union(FontVariantNumericFlags::OLDSTYLE_NUMS),
            "proportional-nums" => flags = flags.union(FontVariantNumericFlags::PROPORTIONAL_NUMS),
            "tabular-nums" => flags = flags.union(FontVariantNumericFlags::TABULAR_NUMS),
            "diagonal-fractions" => {
                flags = flags.union(FontVariantNumericFlags::DIAGONAL_FRACTIONS)
            }
            "stacked-fractions" => flags = flags.union(FontVariantNumericFlags::STACKED_FRACTIONS),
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
) -> Option<(ComputedLineHeight, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal")) {
        return Some((ComputedLineHeight::Normal, "normal".to_owned()));
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    match eval_css_qty(value, ctx)? {
        EvalQty::Number(n) => {
            if n < 0.0 && !is_calc {
                return None;
            }
            let clamped = n.max(0.0);
            let used_px = clamped * ctx.elem_font_size_px;
            Some((
                ComputedLineHeight::Number(FixedFactor::from_f64(clamped)),
                format_css_px(used_px),
            ))
        }
        EvalQty::Px(px) => {
            if px < 0.0 && !is_calc {
                return None;
            }
            let clamped = px.max(0.0);
            Some((
                ComputedLineHeight::Px(FixedPx::from_f64_px(clamped)),
                format_css_px(clamped),
            ))
        }
        EvalQty::Percent(pct) => {
            if pct < 0.0 && !is_calc {
                return None;
            }
            let px = (ctx.elem_font_size_px * (pct.max(0.0) / 100.0)).max(0.0);
            Some((
                ComputedLineHeight::Px(FixedPx::from_f64_px(px)),
                format_css_px(px),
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
    let mut flags = TextDecorationLineFlags::NONE;
    let mut parts = Vec::new();
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "none" if items.len() == 1 => {
                return Some((TextDecorationLineFlags::NONE, "none".to_owned()));
            }
            "underline" => flags = flags.union(TextDecorationLineFlags::UNDERLINE),
            "overline" => flags = flags.union(TextDecorationLineFlags::OVERLINE),
            "line-through" => flags = flags.union(TextDecorationLineFlags::LINE_THROUGH),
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
        let mut lengths = Vec::new();
        let mut color = None;
        for tok in tokens {
            if matches!(tok, CssValue::Ident(s) if s.eq_ignore_ascii_case("inset")) {
                if inset {
                    return None;
                }
                inset = true;
            } else if let Some(px) = eval_css_qty(tok, ctx).as_ref().and_then(EvalQty::to_px) {
                lengths.push(px);
            } else if color.is_none()
                && let Some(c) = eval_css_color(tok, color_ctx)
            {
                color = Some(c);
            } else {
                return None;
            }
        }
        if lengths.len() < 2 || lengths.len() > 4 {
            return None;
        }
        let ox = lengths[0];
        let oy = lengths[1];
        let blur = lengths.get(2).copied().unwrap_or(0.0);
        let spread = lengths.get(3).copied().unwrap_or(0.0);
        if blur < 0.0 {
            return None;
        }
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
        let mut lengths = Vec::new();
        let mut color = None;
        for tok in tokens {
            if let Some(px) = eval_css_qty(tok, ctx).as_ref().and_then(EvalQty::to_px) {
                lengths.push(px);
            } else if color.is_none()
                && let Some(c) = eval_css_color(tok, color_ctx)
            {
                color = Some(c);
            } else {
                return None;
            }
        }
        if lengths.len() < 2 || lengths.len() > 3 {
            return None;
        }
        let ox = lengths[0];
        let oy = lengths[1];
        let blur = lengths.get(2).copied().unwrap_or(0.0);
        if blur < 0.0 {
            return None;
        }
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
        let formatted = match lower.as_str() {
            "blur" => {
                let arg = args.first()?;
                let px = eval_css_qty(arg, ctx)?.to_px()?;
                format!("blur({})", format_css_px(px.max(0.0)))
            }
            "brightness" | "contrast" | "grayscale" | "invert" | "opacity" | "saturate"
            | "sepia" => {
                let arg = args.first()?;
                let num = match eval_css_qty(arg, ctx)? {
                    EvalQty::Number(n) => n,
                    EvalQty::Percent(p) => p / 100.0,
                    _ => return None,
                };
                format!("{lower}({})", format_css_number(num.max(0.0)))
            }
            "hue-rotate" => {
                let arg = args.first()?;
                let deg = eval_css_qty(arg, ctx)?.to_deg()?;
                format!("hue-rotate({}deg)", format_css_number(deg.to_f64_deg()))
            }
            "drop-shadow" => {
                let tokens = match args.first()? {
                    CssValue::List {
                        separator: ListSeparator::Space,
                        items,
                    } => items.as_slice(),
                    _ => args.as_slice(),
                };
                let mut lengths = Vec::new();
                let mut color = None;
                for tok in tokens {
                    if let Some(px) = eval_css_qty(tok, ctx).as_ref().and_then(EvalQty::to_px) {
                        lengths.push(px);
                    } else if color.is_none()
                        && let Some(c) = eval_css_color(tok, color_ctx)
                    {
                        color = Some(c);
                    } else {
                        return None;
                    }
                }
                if lengths.len() < 2 || lengths.len() > 3 {
                    return None;
                }
                let col = color.unwrap_or(color_ctx.current_color);
                let blur = lengths.get(2).copied().unwrap_or(0.0);
                format!(
                    "drop-shadow({} {} {} {})",
                    col.to_css_string(),
                    format_css_px(lengths[0]),
                    format_css_px(lengths[1]),
                    format_css_px(blur)
                )
            }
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

pub(crate) fn eval_background_image(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(Option<Arc<str>>, String)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned()));
    }
    let CssValue::Function { name, args } = value else {
        return None;
    };
    let lower = name.to_ascii_lowercase();
    if lower == "url" {
        let txt = serialize_css_value_raw(value);
        return Some((Some(Arc::from(txt.as_str())), txt));
    }
    if !matches!(
        lower.as_str(),
        "linear-gradient" | "radial-gradient" | "conic-gradient"
    ) {
        return None;
    }
    if args.len() < 2 {
        return None;
    }
    let mut parts = Vec::with_capacity(args.len());
    for (idx, arg) in args.iter().enumerate() {
        if idx == 0 && lower == "linear-gradient" && is_gradient_direction_arg(arg) {
            let dir_txt = format_gradient_direction(arg);
            if !dir_txt.is_empty() {
                parts.push(dir_txt);
            }
        } else {
            let stop_txt = format_gradient_stop(arg, ctx, color_ctx)?;
            parts.push(stop_txt);
        }
    }
    let txt = format!("{lower}({})", parts.join(", "));
    Some((Some(Arc::from(txt.as_str())), txt))
}

fn is_gradient_direction_arg(arg: &CssValue) -> bool {
    match arg {
        CssValue::Dimension { unit, .. } => {
            matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad)
        }
        CssValue::Ident(s) => matches!(s.to_ascii_lowercase().as_str(), "to" | "in"),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.first().is_some_and(is_gradient_direction_arg),
        _ => false,
    }
}

fn format_gradient_direction(arg: &CssValue) -> String {
    let items = match arg {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        // 省略浏览器默认的 `in oklab` 插值空间后缀（与 Chrome getComputedStyle 一致）
        if matches!(&items[i], CssValue::Ident(s) if s.eq_ignore_ascii_case("in"))
            && matches!(items.get(i + 1), Some(CssValue::Ident(sp)) if sp.eq_ignore_ascii_case("oklab"))
        {
            i += 2;
            continue;
        }
        out.push(serialize_css_value_raw(&items[i]).to_ascii_lowercase());
        i += 1;
    }
    out.join(" ")
}

fn format_gradient_stop(
    arg: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    let items = match arg {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let color = eval_css_color(items.first()?, color_ctx)?;
    let mut out = color.to_css_string();
    for pos in &items[1..] {
        let (_, ptxt) = eval_lp(pos, ctx, false)?;
        out.push(' ');
        out.push_str(&ptxt);
    }
    Some(out)
}

pub(crate) fn eval_bg_position_axis(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<(LengthPercentage, String)> {
    if let CssValue::Ident(s) = value {
        let pct = match s.to_ascii_lowercase().as_str() {
            "left" | "top" => 0.0,
            "center" => 50.0,
            "right" | "bottom" => 100.0,
            _ => return None,
        };
        return Some((
            LengthPercentage::Percent(FixedPercent::from_f64_percent(pct)),
            format!("{}%", format_css_number(pct)),
        ));
    }
    eval_lp(value, ctx, false)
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
        other => std::slice::from_ref(other),
    };
    let (x, x_txt) = eval_lp(items.first()?, ctx, false)?;
    let (y, y_txt) = if let Some(second) = items.get(1) {
        eval_lp(second, ctx, false)?
    } else {
        (LengthPercentage::Px(FixedPx::ZERO), "0px".to_owned())
    };
    let txt = if y == LengthPercentage::Px(FixedPx::ZERO) && items.len() <= 2 {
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
        other => std::slice::from_ref(other),
    };
    let parse_one = |v: &CssValue| -> Option<f64> {
        match eval_css_qty(v, ctx)? {
            EvalQty::Number(n) => Some(n),
            EvalQty::Percent(p) => Some(p / 100.0),
            _ => None,
        }
    };
    let sx = parse_one(items.first()?)?;
    let sy = if let Some(s) = items.get(1) {
        parse_one(s)?
    } else {
        sx
    };
    let txt = if (sx - sy).abs() < 1e-6 {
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
    let deg = eval_css_qty(value, ctx)?.to_deg()?;
    Some((
        Some(deg),
        format!("{}deg", format_css_number(deg.to_f64_deg())),
    ))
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
) -> (Option<(LengthPercentage, LengthPercentage)>, String) {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut x = None;
    let mut y = None;
    for item in items {
        if let CssValue::Ident(s) = item {
            match s.to_ascii_lowercase().as_str() {
                "left" => x = Some((LengthPercentage::Px(FixedPx::ZERO), "0px".to_owned())),
                "top" => y = Some((LengthPercentage::Px(FixedPx::ZERO), "0px".to_owned())),
                "center" => {
                    if x.is_none() {
                        x = Some((
                            LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
                            "50%".to_owned(),
                        ));
                    } else if y.is_none() {
                        y = Some((
                            LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
                            "50%".to_owned(),
                        ));
                    }
                }
                "right" => {
                    x = Some((
                        LengthPercentage::Percent(FixedPercent::HUNDRED),
                        "100%".to_owned(),
                    ))
                }
                "bottom" => {
                    y = Some((
                        LengthPercentage::Percent(FixedPercent::HUNDRED),
                        "100%".to_owned(),
                    ))
                }
                _ => {}
            }
        } else if let Some(pair) = eval_lp(item, ctx, false) {
            if x.is_none() {
                x = Some(pair);
            } else if y.is_none() {
                y = Some(pair);
            }
        }
    }
    let (xv, xt) = x.unwrap_or((
        LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        "50%".to_owned(),
    ));
    let (yv, yt) = y.unwrap_or((
        LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        "50%".to_owned(),
    ));
    (Some((xv, yv)), format!("{xt} {yt}"))
}

pub(crate) fn eval_time_seconds(value: &CssValue, ctx: &CalcContext) -> Option<(FixedMs, String)> {
    let first = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.first()?,
        other => other,
    };
    let ms = eval_css_qty(first, ctx)?.to_ms()?;
    let secs = f64::from(ms.millis()) / 1000.0;
    Some((ms, format!("{}s", format_css_number(secs))))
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

pub(crate) fn eval_content_value(value: &CssValue, facts: &Facts) -> Option<String> {
    match value {
        CssValue::Ident(s) if s.eq_ignore_ascii_case("none") => Some("none".to_owned()),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("normal") => Some("normal".to_owned()),
        CssValue::String(s) => Some(escape_css_string_literal(s)),
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("attr") => {
            let val = eval_attr_fn_raw(args, facts)?;
            Some(escape_css_string_literal(&val))
        }
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => {
            let mut combined = String::new();
            for item in items {
                match item {
                    CssValue::String(s) => combined.push_str(s),
                    CssValue::Function { name, args } if name.eq_ignore_ascii_case("attr") => {
                        let v = eval_attr_fn_raw(args, facts)?;
                        combined.push_str(&v);
                    }
                    _ => return None,
                }
            }
            Some(escape_css_string_literal(&combined))
        }
        _ => None,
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

pub(crate) fn format_timing_fn(value: &CssValue) -> String {
    match value {
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("cubic-bezier") => {
            let nums: Vec<String> = args
                .iter()
                .map(|a| match a {
                    CssValue::Number(n) => format_css_number(*n),
                    other => serialize_css_value_raw(other),
                })
                .collect();
            format!("cubic-bezier({})", nums.join(", "))
        }
        other => serialize_css_value_raw(other).to_ascii_lowercase(),
    }
}

pub(crate) fn format_grid_value(value: &CssValue, ctx: &CalcContext) -> String {
    match value {
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("repeat") => {
            let rendered: Vec<String> = args.iter().map(|a| format_grid_value(a, ctx)).collect();
            format!("repeat({})", rendered.join(", "))
        }
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("minmax") => {
            let rendered: Vec<String> = args.iter().map(|a| format_grid_value(a, ctx)).collect();
            format!("minmax({})", rendered.join(", "))
        }
        CssValue::Number(n) if *n == 0.0 => "0px".to_owned(),
        CssValue::Number(n) => format_css_number(*n),
        CssValue::Dimension {
            value: v,
            unit: Unit::Fr,
        } => format!("{}fr", format_css_number(*v)),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .map(|i| match i {
                CssValue::Number(n) => format_css_number(*n),
                other => format_grid_value(other, ctx),
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => format_value_with_lengths(other, ctx),
    }
}

pub(crate) fn format_number_or_ident(value: &CssValue, ctx: &CalcContext) -> String {
    if let Some(EvalQty::Number(n)) = eval_css_qty(value, ctx) {
        format_css_number(n)
    } else {
        serialize_css_value_raw(value).to_ascii_lowercase()
    }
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
        CssValue::Dimension { .. } | CssValue::Calc(_) => {
            if let Some(EvalQty::Px(px)) = eval_css_qty(value, ctx) {
                return format_css_px(px);
            }
            if let Some(EvalQty::Percent(p)) = eval_css_qty(value, ctx) {
                return format!("{}%", format_css_number(p));
            }
            if let Some(EvalQty::Number(n)) = eval_css_qty(value, ctx) {
                return format_css_number(n);
            }
            serialize_css_value_raw(value)
        }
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
