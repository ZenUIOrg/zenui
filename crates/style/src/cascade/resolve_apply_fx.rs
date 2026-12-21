//! 阴影、滤镜与字体特性长手求值辅助（带 `currentColor` 符号继承模板保留）。

use std::collections::BTreeMap;
use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, css_clamp_f64, eval_angle_deg_f64, eval_css_qty, eval_length_px,
    format_css_number, format_css_px,
};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{
    BoxShadowLayer, FilterOp, OpenTypeFeature, OpenTypeVariation, TextIndentFlags, TextShadowLayer,
};
use super::resolve_apply_eval::{eval_integer, eval_lp};
use super::resolve_current_color::CurrentColorTemplate;
use super::resolve_current_color_compound::{
    CompiledBoxShadowLayer, CompiledColorSlot, CompiledCompoundKind, CompiledCompoundTemplate,
    CompiledFilterItem, CompiledTextShadowLayer,
};
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::serialize_css_value_raw;
use super::types::{FixedDeg, FixedFactor, FixedPx, LengthPercentage};

pub(crate) type EvaluatedFilterList = (
    String,
    Option<Arc<[FilterOp]>>,
    Option<CurrentColorTemplate>,
);

pub(crate) type EvaluatedBoxShadow = (
    Option<Arc<[BoxShadowLayer]>>,
    String,
    Option<CurrentColorTemplate>,
);
pub(crate) type EvaluatedTextShadow = (
    Option<Arc<[TextShadowLayer]>>,
    String,
    Option<CurrentColorTemplate>,
);

pub(crate) fn eval_box_shadow(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<EvaluatedBoxShadow> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned(), None));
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
    let mut tmpl_layers = Vec::with_capacity(raw_layers.len());
    let mut has_cc = false;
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
        let mut color_tok: Option<&CssValue> = None;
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
                color_tok = Some(tok);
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
        let color_slot = match color_tok {
            None => {
                has_cc = true;
                CompiledColorSlot::direct_current_color()
            }
            Some(tok) => {
                let (slot, dyn_cc) = CompiledColorSlot::compile(tok, resolved_color, color_ctx);
                if dyn_cc {
                    has_cc = true;
                }
                slot
            }
        };
        let offset_x = FixedPx::from_f64_px(ox);
        let offset_y = FixedPx::from_f64_px(oy);
        let blur_radius = FixedPx::from_f64_px(blur);
        let spread_radius = FixedPx::from_f64_px(spread);
        layers.push(BoxShadowLayer {
            inset,
            offset_x,
            offset_y,
            blur_radius,
            spread_radius,
            color: resolved_color.to_rgba8(),
        });
        let geom = format!(
            "{} {} {} {}{}",
            format_css_px(ox),
            format_css_px(oy),
            format_css_px(blur),
            format_css_px(spread),
            if inset { " inset" } else { "" }
        );
        texts.push(format!("{} {geom}", resolved_color.to_css_string()));
        tmpl_layers.push(CompiledBoxShadowLayer {
            color: color_slot,
            inset,
            offset_x,
            offset_y,
            blur_radius,
            spread_radius,
            geom_css: geom.into_boxed_str(),
        });
    }
    let tmpl = has_cc.then(|| {
        CurrentColorTemplate::Compound(CompiledCompoundTemplate::new(
            CompiledCompoundKind::BoxShadow(tmpl_layers.into_boxed_slice()),
        ))
    });
    Some((Some(Arc::from(layers)), texts.join(", "), tmpl))
}

pub(crate) fn eval_text_shadow(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<EvaluatedTextShadow> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((None, "none".to_owned(), None));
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
    let mut tmpl_layers = Vec::with_capacity(raw_layers.len());
    let mut has_cc = false;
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
        let mut color_tok: Option<&CssValue> = None;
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
                color_tok = Some(tok);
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
        let color_slot = match color_tok {
            None => {
                has_cc = true;
                CompiledColorSlot::direct_current_color()
            }
            Some(tok) => {
                let (slot, dyn_cc) = CompiledColorSlot::compile(tok, resolved_color, color_ctx);
                if dyn_cc {
                    has_cc = true;
                }
                slot
            }
        };
        let offset_x = FixedPx::from_f64_px(ox);
        let offset_y = FixedPx::from_f64_px(oy);
        let blur_radius = FixedPx::from_f64_px(blur);
        layers.push(TextShadowLayer {
            offset_x,
            offset_y,
            blur_radius,
            color: resolved_color.to_rgba8(),
        });
        let geom = format!(
            "{} {} {}",
            format_css_px(ox),
            format_css_px(oy),
            format_css_px(blur)
        );
        texts.push(format!("{} {geom}", resolved_color.to_css_string()));
        tmpl_layers.push(CompiledTextShadowLayer {
            color: color_slot,
            offset_x,
            offset_y,
            blur_radius,
            geom_css: geom.into_boxed_str(),
        });
    }
    let tmpl = has_cc.then(|| {
        CurrentColorTemplate::Compound(CompiledCompoundTemplate::new(
            CompiledCompoundKind::TextShadow(tmpl_layers.into_boxed_slice()),
        ))
    });
    Some((Some(Arc::from(layers)), texts.join(", "), tmpl))
}

pub(crate) fn eval_filter_list(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    allow_url: bool,
) -> Option<EvaluatedFilterList> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(("none".to_owned(), None, None));
    }
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut out = Vec::new();
    let mut ops_out: Vec<FilterOp> = Vec::with_capacity(items.len());
    let mut all_typed = true;
    let mut tmpl_out: Vec<CompiledFilterItem> = Vec::new();
    let mut has_cc = false;
    for item in items {
        let CssValue::Function { name, args } = item else {
            return None;
        };
        let lower = name.to_ascii_lowercase();
        let empty_args = args.is_empty() || matches!(args.as_slice(), [CssValue::Empty]);
        let (formatted, typed_op, tmpl_item) = match lower.as_str() {
            "blur" => {
                let px_clamped = if empty_args {
                    0.0
                } else if args.len() == 1 {
                    let arg = &args[0];
                    let is_calc = matches!(arg, CssValue::Calc(_));
                    let px = eval_length_px(arg, ctx)?;
                    if px < 0.0 && !is_calc {
                        return None;
                    }
                    px.max(0.0)
                } else {
                    return None;
                };
                let s = format!("blur({})", format_css_px(px_clamped));
                let op = FilterOp::Blur(FixedPx::from_f64_px(px_clamped));
                let t = CompiledFilterItem::Static {
                    css: s.clone().into_boxed_str(),
                    op: Some(op),
                };
                (s, Some(op), t)
            }
            "brightness" | "contrast" | "grayscale" | "invert" | "opacity" | "saturate"
            | "sepia" => {
                let clamped = if empty_args {
                    1.0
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
                    if matches!(lower.as_str(), "grayscale" | "invert" | "opacity" | "sepia") {
                        css_clamp_f64(num, 0.0, 1.0)
                    } else if num.is_nan() || num <= 0.0 {
                        0.0
                    } else {
                        num
                    }
                } else {
                    return None;
                };
                let s = format!("{lower}({})", format_css_number(clamped));
                let factor = FixedFactor::from_f64(clamped);
                let op = match lower.as_str() {
                    "brightness" => FilterOp::Brightness(factor),
                    "contrast" => FilterOp::Contrast(factor),
                    "grayscale" => FilterOp::Grayscale(factor),
                    "invert" => FilterOp::Invert(factor),
                    "opacity" => FilterOp::Opacity(factor),
                    "saturate" => FilterOp::Saturate(factor),
                    "sepia" => FilterOp::Sepia(factor),
                    _ => unreachable!(),
                };
                let t = CompiledFilterItem::Static {
                    css: s.clone().into_boxed_str(),
                    op: Some(op),
                };
                (s, Some(op), t)
            }
            "hue-rotate" => {
                let deg = if empty_args {
                    0.0
                } else if args.len() == 1 {
                    let arg = &args[0];
                    eval_angle_deg_f64(arg, ctx, true)?
                } else {
                    return None;
                };
                let s = format!("hue-rotate({}deg)", format_css_number(deg));
                let deg_for_fixed = if !deg.is_finite() {
                    0.0
                } else if deg.abs() > 2_000_000.0 {
                    deg.rem_euclid(360.0)
                } else {
                    deg
                };
                let op = FilterOp::HueRotate(FixedDeg::from_f64_deg(deg_for_fixed));
                let t = CompiledFilterItem::Static {
                    css: s.clone().into_boxed_str(),
                    op: Some(op),
                };
                (s, Some(op), t)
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
                let mut color_tok: Option<&CssValue> = None;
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
                        color_tok = Some(tok);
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
                let color_slot = match color_tok {
                    None => {
                        has_cc = true;
                        CompiledColorSlot::direct_current_color()
                    }
                    Some(tok) => {
                        let (slot, dyn_cc) = CompiledColorSlot::compile(tok, col, color_ctx);
                        if dyn_cc {
                            has_cc = true;
                        }
                        slot
                    }
                };
                let (blur_raw, blur_is_calc) = lengths.get(2).copied().unwrap_or((0.0, false));
                if blur_raw < 0.0 && !blur_is_calc {
                    return None;
                }
                let blur_clamped = blur_raw.max(0.0);
                let offset_x = FixedPx::from_f64_px(lengths[0].0);
                let offset_y = FixedPx::from_f64_px(lengths[1].0);
                let blur_radius = FixedPx::from_f64_px(blur_clamped);
                let geom = format!(
                    "{} {} {}",
                    format_css_px(lengths[0].0),
                    format_css_px(lengths[1].0),
                    format_css_px(blur_clamped)
                );
                let formatted = format!("drop-shadow({} {geom})", col.to_css_string());
                let op = FilterOp::DropShadow {
                    offset_x,
                    offset_y,
                    blur_radius,
                    color: col.to_rgba8(),
                };
                let tmpl = CompiledFilterItem::DropShadow {
                    color: color_slot,
                    offset_x,
                    offset_y,
                    blur_radius,
                    geom_css: geom.into_boxed_str(),
                };
                (formatted, Some(op), tmpl)
            }
            "url" if allow_url && args.len() == 1 => {
                let s = serialize_css_value_raw(item);
                let t = CompiledFilterItem::Static {
                    css: s.clone().into_boxed_str(),
                    op: None,
                };
                (s, None, t)
            }
            _ => return None,
        };
        out.push(formatted);
        if let Some(op) = typed_op {
            ops_out.push(op);
        } else {
            all_typed = false;
        }
        tmpl_out.push(tmpl_item);
    }
    if out.is_empty() {
        Some(("none".to_owned(), None, None))
    } else {
        let typed = (all_typed && !ops_out.is_empty()).then(|| Arc::from(ops_out));
        Some((
            out.join(" "),
            typed,
            has_cc.then(|| {
                CurrentColorTemplate::Compound(CompiledCompoundTemplate::new(
                    CompiledCompoundKind::FilterList(tmpl_out.into_boxed_slice()),
                ))
            }),
        ))
    }
}

pub(crate) fn extract_font_family_name(item: &CssValue) -> String {
    match item {
        CssValue::String(s) => s.clone(),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .filter_map(|v| match v {
                CssValue::String(s) => Some(std::borrow::Cow::Borrowed(s.as_str())),
                other => super::value::extract_ident_text(other),
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => {
            if let Some(s) = super::value::extract_ident_text(other) {
                s.into_owned()
            } else {
                zenui_css::lexer::trim_css_ascii_ws(&serialize_css_value_raw(other))
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_owned()
            }
        }
    }
}

pub(crate) fn is_predefined_list_style_keyword(lower: &str) -> bool {
    matches!(
        lower,
        "none"
            | "disc"
            | "circle"
            | "square"
            | "decimal"
            | "decimal-leading-zero"
            | "lower-roman"
            | "upper-roman"
            | "lower-greek"
            | "lower-latin"
            | "upper-latin"
            | "armenian"
            | "georgian"
            | "lower-alpha"
            | "upper-alpha"
            | "disclosure-open"
            | "disclosure-closed"
            | "cjk-decimal"
            | "hiragana"
            | "katakana"
            | "hiragana-iroha"
            | "katakana-iroha"
            | "korean-hangul-formal"
            | "simp-chinese-informal"
            | "trad-chinese-informal"
    )
}

pub(crate) fn is_opentype_tag(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

pub(crate) fn eval_font_feature_settings(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<(Option<Arc<str>>, Vec<OpenTypeFeature>)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal")) {
        return Some((None, Vec::new()));
    }
    let entries = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if entries.is_empty() || entries.len() > super::text_types::MAX_INTERNED_FONT_SETTINGS_ENTRIES {
        return None;
    }
    // CSS Fonts 4：重复 OpenType 特性标签以最后一次声明为准，计算值按标签 ASCII 码点升序序列化。
    let mut rendered: BTreeMap<&str, (String, u32)> = BTreeMap::new();
    for entry in entries {
        let parts = match entry {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        let CssValue::String(tag) = parts.first()? else {
            return None;
        };
        if !is_opentype_tag(tag) {
            return None;
        }
        let quoted = escape_css_string_literal(tag);
        let (formatted, feat_val) = match parts.len() {
            1 => (quoted, 1_u32),
            2 => match &parts[1] {
                CssValue::Ident(kw) if kw.eq_ignore_ascii_case("on") => (quoted, 1_u32),
                CssValue::Ident(kw) if kw.eq_ignore_ascii_case("off") => {
                    (format!("{quoted} 0"), 0_u32)
                }
                other => {
                    let is_calc = matches!(other, CssValue::Calc(_));
                    let n = eval_integer(other, calc_ctx)?;
                    if !is_calc && n < 0 {
                        return None;
                    }
                    let n = n.max(0) as u32;
                    if n == 1 {
                        (quoted, 1)
                    } else {
                        (format!("{quoted} {n}"), n)
                    }
                }
            },
            _ => return None,
        };
        rendered.insert(tag.as_str(), (formatted, feat_val));
    }
    let mut joined = Vec::with_capacity(rendered.len());
    let mut typed = Vec::with_capacity(rendered.len());
    for (tag, (formatted, feat_val)) in rendered {
        let b = tag.as_bytes();
        typed.push(OpenTypeFeature {
            tag: [b[0], b[1], b[2], b[3]],
            value: feat_val,
        });
        joined.push(formatted);
    }
    Some((Some(Arc::from(joined.join(", ").as_str())), typed))
}

pub(crate) fn eval_font_variation_settings(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<(Option<Arc<str>>, Vec<OpenTypeVariation>)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal")) {
        return Some((None, Vec::new()));
    }
    let entries = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if entries.is_empty() || entries.len() > super::text_types::MAX_INTERNED_FONT_SETTINGS_ENTRIES {
        return None;
    }
    // CSS Fonts 4：重复变体轴标签以最后一次声明为准，计算值按标签 ASCII 码点升序序列化。
    let mut rendered: BTreeMap<&str, (String, f32)> = BTreeMap::new();
    for entry in entries {
        let CssValue::List {
            separator: ListSeparator::Space,
            items,
        } = entry
        else {
            return None;
        };
        if items.len() != 2 {
            return None;
        }
        let CssValue::String(tag) = &items[0] else {
            return None;
        };
        if !is_opentype_tag(tag) {
            return None;
        }
        let num = eval_css_qty(&items[1], calc_ctx)?.to_number()?;
        if !num.is_finite() && !matches!(items[1], CssValue::Calc(_)) {
            return None;
        }
        let f32_val = if num.is_nan() {
            0.0_f32
        } else {
            num.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32
        };
        rendered.insert(
            tag.as_str(),
            (
                format!(
                    "{} {}",
                    escape_css_string_literal(tag),
                    format_css_number(num)
                ),
                f32_val,
            ),
        );
    }
    let mut joined = Vec::with_capacity(rendered.len());
    let mut typed = Vec::with_capacity(rendered.len());
    for (tag, (formatted, f32_val)) in rendered {
        let b = tag.as_bytes();
        typed.push(OpenTypeVariation::new([b[0], b[1], b[2], b[3]], f32_val));
        joined.push(formatted);
    }
    Some((Some(Arc::from(joined.join(", ").as_str())), typed))
}

/// 求值并按 Chrome 规范顺序序列化 `text-indent`：`<length-percentage> [hanging] [each-line]`。
pub(crate) fn eval_text_indent(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<(LengthPercentage, TextIndentFlags, String)> {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if items.is_empty() || items.len() > 3 {
        return None;
    }
    let mut lp_pair: Option<(LengthPercentage, String)> = None;
    let mut hanging = false;
    let mut each_line = false;
    for item in items {
        if let CssValue::Ident(s) = item {
            if s.eq_ignore_ascii_case("hanging") {
                if hanging {
                    return None;
                }
                hanging = true;
                continue;
            }
            if s.eq_ignore_ascii_case("each-line") {
                if each_line {
                    return None;
                }
                each_line = true;
                continue;
            }
            return None;
        }
        if lp_pair.is_some() {
            return None;
        }
        lp_pair = Some(eval_lp(item, calc_ctx, false)?);
    }
    let (lp, mut txt) = lp_pair?;
    if hanging {
        txt.push_str(" hanging");
    }
    if each_line {
        txt.push_str(" each-line");
    }
    Some((lp, TextIndentFlags::from_flags(hanging, each_line), txt))
}

/// 求值并规范序列化 `touch-action`（轴序 `x -> y -> pinch-zoom`，`pan-x pan-y pinch-zoom` 归约为 `manipulation`）。
pub(crate) fn eval_touch_action(value: &CssValue) -> Option<String> {
    if let CssValue::Ident(s) = value {
        let lower = s.to_ascii_lowercase();
        if matches!(lower.as_str(), "auto" | "none" | "manipulation") {
            return Some(lower);
        }
    }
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
    let mut pan_x: Option<&'static str> = None;
    let mut pan_y: Option<&'static str> = None;
    let mut pinch_zoom = false;
    for item in items {
        let CssValue::Ident(s) = item else {
            return None;
        };
        match s.to_ascii_lowercase().as_str() {
            "pan-x" if pan_x.is_none() => pan_x = Some("pan-x"),
            "pan-left" if pan_x.is_none() => pan_x = Some("pan-left"),
            "pan-right" if pan_x.is_none() => pan_x = Some("pan-right"),
            "pan-y" if pan_y.is_none() => pan_y = Some("pan-y"),
            "pan-up" if pan_y.is_none() => pan_y = Some("pan-up"),
            "pan-down" if pan_y.is_none() => pan_y = Some("pan-down"),
            "pinch-zoom" if !pinch_zoom => pinch_zoom = true,
            _ => return None,
        }
    }
    if pan_x == Some("pan-x") && pan_y == Some("pan-y") && pinch_zoom {
        return Some("manipulation".to_owned());
    }
    let mut parts = Vec::with_capacity(3);
    if let Some(x) = pan_x {
        parts.push(x);
    }
    if let Some(y) = pan_y {
        parts.push(y);
    }
    if pinch_zoom {
        parts.push("pinch-zoom");
    }
    Some(parts.join(" "))
}

/// 校验并规范化 CSS Counter Styles 3 `symbols()` 函数（匹配 Chrome 158 规则）：
/// 仅接受 `<symbols-type>? <string>+`（拒绝 `<image>`）；`alphabetic`/`numeric` 至少需要 2 个字符串，
/// 其余类型至少需要 1 个字符串；规范序列化小写函数名与类型并省略默认 `symbolic`。
pub(crate) fn format_canonical_symbols_fn(v: &CssValue) -> Option<String> {
    let CssValue::Function { name, args } = v else {
        return None;
    };
    if !name.eq_ignore_ascii_case("symbols") {
        return None;
    }
    let [only] = args.as_slice() else {
        return None;
    };
    let items: &[CssValue] = match only {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::List { .. } => return None,
        other => std::slice::from_ref(other),
    };
    if items.is_empty() {
        return None;
    }
    let (sym_type, min_syms, syms) = if let CssValue::Ident(sys) = &items[0] {
        let lower = sys.to_ascii_lowercase();
        match lower.as_str() {
            "cyclic" | "fixed" => (Some(lower), 1usize, &items[1..]),
            "symbolic" => (None, 1usize, &items[1..]),
            "numeric" | "alphabetic" => (Some(lower), 2usize, &items[1..]),
            _ => return None,
        }
    } else {
        (None, 1usize, items)
    };
    if syms.len() < min_syms {
        return None;
    }
    let mut parts = Vec::with_capacity(syms.len() + usize::from(sym_type.is_some()));
    if let Some(ty) = sym_type {
        parts.push(ty);
    }
    for item in syms {
        let CssValue::String(s) = item else {
            return None;
        };
        parts.push(escape_css_string_literal(s));
    }
    Some(format!("symbols({})", parts.join(" ")))
}

/// 求值并按 CSS Scroll Snap 1 最短序列化规则规范化 `scroll-snap-align`（相同双值折叠为单值）。
pub(crate) fn eval_scroll_snap_align(value: &CssValue) -> Option<String> {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let check_kw = |v: &CssValue| -> Option<&'static str> {
        let CssValue::Ident(s) = v else {
            return None;
        };
        match s.to_ascii_lowercase().as_str() {
            "none" => Some("none"),
            "start" => Some("start"),
            "end" => Some("end"),
            "center" => Some("center"),
            _ => None,
        }
    };
    match items {
        [a] => Some(check_kw(a)?.to_owned()),
        [a, b] => {
            let ka = check_kw(a)?;
            let kb = check_kw(b)?;
            if ka == kb {
                Some(ka.to_owned())
            } else {
                Some(format!("{ka} {kb}"))
            }
        }
        _ => None,
    }
}

/// 求值并按 CSS Overflow 3 规范序序列化 `scrollbar-gutter`（`both-edges stable` -> `stable both-edges`）。
pub(crate) fn eval_scrollbar_gutter(value: &CssValue) -> Option<String> {
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    match items {
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("auto") => Some("auto".to_owned()),
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("stable") => Some("stable".to_owned()),
        [CssValue::Ident(a), CssValue::Ident(b)]
            if (a.eq_ignore_ascii_case("stable") && b.eq_ignore_ascii_case("both-edges"))
                || (a.eq_ignore_ascii_case("both-edges") && b.eq_ignore_ascii_case("stable")) =>
        {
            Some("stable both-edges".to_owned())
        }
        _ => None,
    }
}
