//! 背景图层（`background-image` / `position` / `repeat` / `origin` / `clip` / `attachment`）与 `object-position` 求值辅助。

use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, css_clamp_f64, eval_angle_percentage_qty, eval_css_qty,
    format_css_number, format_css_px, format_length_percentage,
};
use super::capability_calc::{is_resolution_unit, space_items};
use super::capability_images::{
    is_valid_conic_gradient_prelude, is_valid_linear_gradient_prelude,
    is_valid_radial_gradient_prelude,
};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{
    BackgroundAttachmentVal, BackgroundBoxVal, BackgroundRepeatVal, BlendModeVal, FontStyleVal,
};
use super::resolve_apply_eval::eval_lp;
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::serialize_css_value_raw;
use super::shorthand_bg_font::normalize_position_strict;
use super::types::{DeferredMathNode, FixedPercent, FixedPx, LengthPercentage, MathLengthId};

pub(crate) fn eval_single_image_fn(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    let CssValue::Function { name, args } = value else {
        return None;
    };
    let lower = name.to_ascii_lowercase();
    if lower == "url" {
        return Some(serialize_css_value_raw(value));
    }
    if lower == "image-set" {
        return eval_image_set(args, ctx, color_ctx);
    }
    let is_linear = matches!(
        lower.as_str(),
        "linear-gradient" | "repeating-linear-gradient"
    );
    let is_radial = matches!(
        lower.as_str(),
        "radial-gradient" | "repeating-radial-gradient"
    );
    let is_conic = matches!(
        lower.as_str(),
        "conic-gradient" | "repeating-conic-gradient"
    );
    if !is_linear && !is_radial && !is_conic {
        return None;
    }
    if args.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(args.len());
    let mut stop_start = 0usize;
    let has_prelude = args.len() >= 2
        && ((is_linear && is_valid_linear_gradient_prelude(&args[0], true))
            || (is_radial && is_valid_radial_gradient_prelude(&args[0], true))
            || (is_conic && is_valid_conic_gradient_prelude(&args[0], true)));
    if has_prelude {
        let pre_txt = format_gradient_prelude(&args[0], ctx, is_linear, is_conic);
        if !pre_txt.is_empty() {
            parts.push(pre_txt);
        }
        stop_start = 1;
    }
    let stop_args = &args[stop_start..];
    if stop_args.is_empty() {
        return None;
    }
    let mut prev_was_hint = false;
    for (rel_idx, arg) in stop_args.iter().enumerate() {
        let can_be_hint = rel_idx > 0 && rel_idx + 1 < stop_args.len() && !prev_was_hint;
        if let Some(stop_txt) = format_gradient_stop(arg, ctx, color_ctx, is_conic) {
            parts.push(stop_txt);
            prev_was_hint = false;
        } else if can_be_hint && let Some(hint_txt) = format_gradient_hint(arg, ctx, is_conic) {
            parts.push(hint_txt);
            prev_was_hint = true;
        } else {
            return None;
        }
    }
    Some(format!("{lower}({})", parts.join(", ")))
}

fn eval_image_set(
    args: &[CssValue],
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if args.is_empty() {
        return None;
    }
    let mut rendered = Vec::with_capacity(args.len());
    for opt in args {
        let items = space_items(opt)?;
        let (src, rest) = items.split_first()?;
        let src_txt = match src {
            CssValue::String(s) => format!("url({})", escape_css_string_literal(s)),
            CssValue::Function { name, .. } if name.eq_ignore_ascii_case("url") => {
                serialize_css_value_raw(src)
            }
            CssValue::Function { name, .. } if !name.eq_ignore_ascii_case("image-set") => {
                eval_single_image_fn(src, ctx, color_ctx)?
            }
            _ => return None,
        };
        let mut res_txt: Option<String> = None;
        let mut type_txt: Option<String> = None;
        for extra in rest {
            if let CssValue::Function { name, args: targs } = extra
                && name.eq_ignore_ascii_case("type")
                && let [CssValue::String(mime)] = targs.as_slice()
                && type_txt.is_none()
            {
                type_txt = Some(format!("type({})", escape_css_string_literal(mime)));
            } else if res_txt.is_none() {
                let dppx = match extra {
                    CssValue::Dimension { value, unit }
                        if value.is_finite() && *value >= 0.0 && is_resolution_unit(unit) =>
                    {
                        eval_css_qty(extra, ctx)?.to_dppx()?
                    }
                    CssValue::Calc(_) => eval_css_qty(extra, ctx)?.to_dppx()?,
                    _ => return None,
                };
                let clamped = if dppx.is_nan() || dppx <= 0.0 {
                    0.0
                } else {
                    dppx
                };
                res_txt = Some(format!("{}dppx", format_css_number(clamped)));
            } else {
                return None;
            }
        }
        let res = res_txt.unwrap_or_else(|| "1dppx".to_owned());
        if let Some(ty) = type_txt {
            rendered.push(format!("{src_txt} {res} {ty}"));
        } else {
            rendered.push(format!("{src_txt} {res}"));
        }
    }
    Some(format!("image-set({})", rendered.join(", ")))
}

fn eval_single_background_image(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some("none".to_owned());
    }
    eval_single_image_fn(value, ctx, color_ctx)
}

pub(crate) fn eval_background_image(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(Option<Arc<str>>, String)> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut rendered = Vec::with_capacity(layers.len());
    for layer in layers {
        rendered.push(eval_single_background_image(layer, ctx, color_ctx)?);
    }
    if rendered.len() == 1 && rendered[0] == "none" {
        return Some((None, "none".to_owned()));
    }
    let txt = rendered.join(", ");
    Some((Some(Arc::from(txt.as_str())), txt))
}

fn format_gradient_prelude(
    arg: &CssValue,
    ctx: &CalcContext,
    is_linear: bool,
    is_conic: bool,
) -> String {
    let items = match arg {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut out = Vec::new();
    let mut i = 0;
    let mut after_at = false;
    while i < items.len() {
        // 省略浏览器默认的 `in oklab` 插值空间后缀（与 Chrome getComputedStyle 一致）
        if matches!(&items[i], CssValue::Ident(s) if s.eq_ignore_ascii_case("in"))
            && matches!(items.get(i + 1), Some(CssValue::Ident(sp)) if sp.eq_ignore_ascii_case("oklab"))
        {
            i += 2;
            continue;
        }
        if matches!(&items[i], CssValue::Ident(s) if s.eq_ignore_ascii_case("at")) {
            after_at = true;
        }
        let formatted = match &items[i] {
            CssValue::Number(n) if *n == 0.0 => {
                if is_linear || (is_conic && !after_at) {
                    "0deg".to_owned()
                } else {
                    "0px".to_owned()
                }
            }
            CssValue::Dimension { .. } | CssValue::Calc(_) => match eval_css_qty(&items[i], ctx) {
                Some(EvalQty::Px(px)) => format_css_px(px),
                Some(EvalQty::Deg(d)) => format!("{}deg", format_css_number(d)),
                Some(EvalQty::Percent(p)) => format!("{}%", format_css_number(p)),
                _ => serialize_css_value_raw(&items[i]).to_ascii_lowercase(),
            },
            other => serialize_css_value_raw(other).to_ascii_lowercase(),
        };
        out.push(formatted);
        i += 1;
    }
    out.join(" ")
}

fn format_gradient_stop_pos(pos: &CssValue, ctx: &CalcContext, is_conic: bool) -> Option<String> {
    if is_conic {
        match eval_angle_percentage_qty(pos, ctx)? {
            EvalQty::Deg(d) => Some(format!("{}deg", format_css_number(d))),
            EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
            _ => None,
        }
    } else {
        eval_lp(pos, ctx, false).map(|(_, txt)| txt)
    }
}

fn format_gradient_hint(arg: &CssValue, ctx: &CalcContext, is_conic: bool) -> Option<String> {
    if matches!(arg, CssValue::List { .. }) {
        return None;
    }
    format_gradient_stop_pos(arg, ctx, is_conic)
}

fn format_gradient_stop(
    arg: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    is_conic: bool,
) -> Option<String> {
    let items = match arg {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if items.len() > 3 {
        return None;
    }
    let color = eval_css_color(items.first()?, color_ctx)?;
    let mut out = color.to_css_string();
    for pos in &items[1..] {
        let ptxt = format_gradient_stop_pos(pos, ctx, is_conic)?;
        out.push(' ');
        out.push_str(&ptxt);
    }
    Some(out)
}

fn eval_single_bg_position_axis(
    value: &CssValue,
    ctx: &CalcContext,
    is_x_axis: bool,
) -> Option<(LengthPercentage, String)> {
    let parts: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (start_kw, end_kw) = if is_x_axis {
        ("left", "right")
    } else {
        ("top", "bottom")
    };
    match parts {
        [CssValue::Ident(s)] => {
            let lower = s.to_ascii_lowercase();
            let pct = if lower == start_kw {
                0.0
            } else if lower == "center" {
                50.0
            } else if lower == end_kw {
                100.0
            } else {
                return None;
            };
            Some((
                LengthPercentage::Percent(FixedPercent::from_f64_percent(pct)),
                format!("{}%", format_css_number(pct)),
            ))
        }
        [single] => eval_lp(single, ctx, false),
        [CssValue::Ident(edge), offset] => {
            let lower = edge.to_ascii_lowercase();
            let (lp, txt) = eval_lp(offset, ctx, false)?;
            if lower == start_kw {
                Some((lp, txt))
            } else if lower == end_kw {
                match lp {
                    LengthPercentage::Px(px) => {
                        let v = px.to_f64_px();
                        if v.abs() < 1e-9 {
                            Some((
                                LengthPercentage::Percent(FixedPercent::HUNDRED),
                                "100%".to_owned(),
                            ))
                        } else {
                            let calc_lp = LengthPercentage::Calc {
                                percent: FixedPercent::HUNDRED,
                                px: FixedPx::from_f64_px(-v),
                            };
                            Some((calc_lp, format_length_percentage(calc_lp)))
                        }
                    }
                    LengthPercentage::Percent(pct) => {
                        let rem = 100.0 - pct.to_f64_percent();
                        Some((
                            LengthPercentage::Percent(FixedPercent::from_f64_percent(rem)),
                            format!("{}%", format_css_number(rem)),
                        ))
                    }
                    LengthPercentage::Calc { percent, px } => {
                        let calc_lp = LengthPercentage::Calc {
                            percent: FixedPercent::from_f64_percent(
                                100.0 - percent.to_f64_percent(),
                            ),
                            px: FixedPx::from_f64_px(-px.to_f64_px()),
                        };
                        Some((calc_lp, format_length_percentage(calc_lp)))
                    }
                    LengthPercentage::Math(id) => {
                        let inner = id.clone_node()?;
                        let sub = DeferredMathNode::Sub(
                            Box::new(DeferredMathNode::Percent(FixedPercent::HUNDRED)),
                            Box::new(inner),
                        );
                        let new_lp = MathLengthId::try_intern(sub).map(LengthPercentage::Math)?;
                        Some((new_lp, format_length_percentage(new_lp)))
                    }
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(crate) fn eval_bg_position_axis(
    value: &CssValue,
    ctx: &CalcContext,
    is_x_axis: bool,
) -> Option<(LengthPercentage, String)> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut first_lp = None;
    let mut parts = Vec::with_capacity(layers.len());
    for layer in layers {
        let (lp, txt) = eval_single_bg_position_axis(layer, ctx, is_x_axis)?;
        if first_lp.is_none() {
            first_lp = Some(lp);
        }
        parts.push(txt);
    }
    Some((first_lp?, parts.join(", ")))
}

fn eval_single_bg_repeat(layer: &CssValue) -> Option<(BackgroundRepeatVal, String)> {
    let items: &[CssValue] = match layer {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    match items {
        [CssValue::Ident(s)] => {
            let lower = s.to_ascii_lowercase();
            let v = match lower.as_str() {
                "repeat" => BackgroundRepeatVal::Repeat,
                "no-repeat" => BackgroundRepeatVal::NoRepeat,
                "repeat-x" => BackgroundRepeatVal::RepeatX,
                "repeat-y" => BackgroundRepeatVal::RepeatY,
                "round" => BackgroundRepeatVal::Round,
                "space" => BackgroundRepeatVal::Space,
                _ => return None,
            };
            Some((v, lower))
        }
        [CssValue::Ident(a), CssValue::Ident(b)] => {
            let la = a.to_ascii_lowercase();
            let lb = b.to_ascii_lowercase();
            let valid = |x: &str| matches!(x, "repeat" | "no-repeat" | "round" | "space");
            if !valid(&la) || !valid(&lb) {
                return None;
            }
            match (la.as_str(), lb.as_str()) {
                ("repeat", "no-repeat") => {
                    Some((BackgroundRepeatVal::RepeatX, "repeat-x".to_owned()))
                }
                ("no-repeat", "repeat") => {
                    Some((BackgroundRepeatVal::RepeatY, "repeat-y".to_owned()))
                }
                ("repeat", "repeat") => Some((BackgroundRepeatVal::Repeat, "repeat".to_owned())),
                ("no-repeat", "no-repeat") => {
                    Some((BackgroundRepeatVal::NoRepeat, "no-repeat".to_owned()))
                }
                ("round", "round") => Some((BackgroundRepeatVal::Round, "round".to_owned())),
                ("space", "space") => Some((BackgroundRepeatVal::Space, "space".to_owned())),
                _ => {
                    let first_enum = match la.as_str() {
                        "repeat" => BackgroundRepeatVal::Repeat,
                        "no-repeat" => BackgroundRepeatVal::NoRepeat,
                        "round" => BackgroundRepeatVal::Round,
                        _ => BackgroundRepeatVal::Space,
                    };
                    Some((first_enum, format!("{la} {lb}")))
                }
            }
        }
        _ => None,
    }
}

pub(crate) fn eval_background_repeat_list(
    value: &CssValue,
) -> Option<(BackgroundRepeatVal, String)> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut first = None;
    let mut texts = Vec::with_capacity(layers.len());
    for layer in layers {
        let (val, txt) = eval_single_bg_repeat(layer)?;
        if first.is_none() {
            first = Some(val);
        }
        texts.push(txt);
    }
    Some((first?, texts.join(", ")))
}

pub(crate) fn parse_background_box_layer(
    layer: &CssValue,
    allow_text: bool,
) -> Option<(BackgroundBoxVal, &'static str)> {
    match layer {
        CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
            "border-box" => Some((BackgroundBoxVal::BorderBox, "border-box")),
            "padding-box" => Some((BackgroundBoxVal::PaddingBox, "padding-box")),
            "content-box" => Some((BackgroundBoxVal::ContentBox, "content-box")),
            "text" if allow_text => Some((BackgroundBoxVal::Text, "text")),
            "border-area" if allow_text => Some((BackgroundBoxVal::BorderArea, "border-area")),
            _ => None,
        },
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } if allow_text && items.len() == 2 => match (&items[0], &items[1]) {
            (CssValue::Ident(a), CssValue::Ident(b))
                if (a.eq_ignore_ascii_case("border-area") && b.eq_ignore_ascii_case("text"))
                    || (a.eq_ignore_ascii_case("text")
                        && b.eq_ignore_ascii_case("border-area")) =>
            {
                Some((BackgroundBoxVal::BorderAreaText, "border-area text"))
            }
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn eval_background_box_list(
    value: &CssValue,
    allow_text: bool,
) -> Option<(BackgroundBoxVal, String)> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut first = None;
    let mut texts = Vec::with_capacity(layers.len());
    for layer in layers {
        let (v, canon) = parse_background_box_layer(layer, allow_text)?;
        if first.is_none() {
            first = Some(v);
        }
        texts.push(canon);
    }
    Some((first?, texts.join(", ")))
}

pub(crate) fn eval_background_attachment_list(
    value: &CssValue,
) -> Option<(BackgroundAttachmentVal, String)> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut first = None;
    let mut texts = Vec::with_capacity(layers.len());
    for layer in layers {
        let CssValue::Ident(s) = layer else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        let v = match lower.as_str() {
            "scroll" => BackgroundAttachmentVal::Scroll,
            "fixed" => BackgroundAttachmentVal::Fixed,
            "local" => BackgroundAttachmentVal::Local,
            _ => return None,
        };
        if first.is_none() {
            first = Some(v);
        }
        texts.push(lower);
    }
    Some((first?, texts.join(", ")))
}

pub(crate) fn eval_object_position_value(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<String> {
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (x_val, y_val) = normalize_position_strict(items)?;
    let (_, xt) = eval_single_bg_position_axis(&x_val, calc_ctx, true)?;
    let (_, yt) = eval_single_bg_position_axis(&y_val, calc_ctx, false)?;
    Some(format!("{xt} {yt}"))
}

pub(crate) fn eval_blend_mode_list(
    value: &CssValue,
    allow_comma: bool,
    allow_plus_lighter: bool,
) -> Option<(BlendModeVal, String)> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } if allow_comma => items.as_slice(),
        CssValue::List { .. } => return None,
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut first = None;
    let mut texts = Vec::with_capacity(layers.len());
    for layer in layers {
        let CssValue::Ident(s) = layer else {
            return None;
        };
        let mode = BlendModeVal::from_css(s, allow_plus_lighter)?;
        if first.is_none() {
            first = Some(mode);
        }
        texts.push(mode.as_css_str());
    }
    Some((first?, texts.join(", ")))
}

pub(crate) fn eval_font_style(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<(FontStyleVal, String)> {
    match value {
        CssValue::Ident(s) => {
            let lower = s.to_ascii_lowercase();
            let val = match lower.as_str() {
                "normal" => FontStyleVal::Normal,
                "italic" => FontStyleVal::Italic,
                "oblique" => FontStyleVal::Oblique,
                _ => return None,
            };
            Some((val, lower))
        }
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } if items.len() == 2 => {
            let CssValue::Ident(kw) = &items[0] else {
                return None;
            };
            if !kw.eq_ignore_ascii_case("oblique") {
                return None;
            }
            let is_calc = matches!(items[1], CssValue::Calc(_));
            let EvalQty::Deg(raw_deg) = eval_css_qty(&items[1], calc_ctx)? else {
                return None;
            };
            if !is_calc && (!raw_deg.is_finite() || !(-90.0..=90.0).contains(&raw_deg)) {
                return None;
            }
            let deg = css_clamp_f64(raw_deg, -90.0, 90.0);
            if deg.abs() < 1e-9 {
                return Some((FontStyleVal::Normal, "normal".to_owned()));
            }
            Some((
                FontStyleVal::Oblique,
                format!("oblique {}deg", format_css_number(deg)),
            ))
        }
        _ => None,
    }
}
