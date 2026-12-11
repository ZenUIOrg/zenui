//! 背景图层（`background-image` / `position` / `repeat` / `origin` / `clip` / `attachment`）与 `object-position` 求值辅助。

use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator, Unit};

use super::calc_eval::{CalcContext, format_css_number};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{BackgroundAttachmentVal, BackgroundBoxVal, BackgroundRepeatVal};
use super::resolve_apply_eval::eval_lp;
use super::shorthand::serialize_css_value_raw;
use super::shorthand_bg_font::normalize_position_1_or_2;
use super::types::{FixedPercent, LengthPercentage};

fn eval_single_background_image(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some("none".to_owned());
    }
    let CssValue::Function { name, args } = value else {
        return None;
    };
    let lower = name.to_ascii_lowercase();
    if lower == "url" || lower == "image-set" {
        return Some(serialize_css_value_raw(value));
    }
    if !matches!(
        lower.as_str(),
        "linear-gradient"
            | "radial-gradient"
            | "conic-gradient"
            | "repeating-linear-gradient"
            | "repeating-radial-gradient"
            | "repeating-conic-gradient"
    ) {
        return None;
    }
    if args.len() < 2 {
        return None;
    }
    let mut parts = Vec::with_capacity(args.len());
    for (idx, arg) in args.iter().enumerate() {
        if idx == 0
            && (lower == "linear-gradient" || lower == "repeating-linear-gradient")
            && is_gradient_direction_arg(arg)
        {
            let dir_txt = format_gradient_direction(arg);
            if !dir_txt.is_empty() {
                parts.push(dir_txt);
            }
        } else {
            let stop_txt = format_gradient_stop(arg, ctx, color_ctx)?;
            parts.push(stop_txt);
        }
    }
    Some(format!("{lower}({})", parts.join(", ")))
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

fn eval_single_bg_position_axis(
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

pub(crate) fn eval_bg_position_axis(
    value: &CssValue,
    ctx: &CalcContext,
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
        let (lp, txt) = eval_single_bg_position_axis(layer, ctx)?;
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
        let CssValue::Ident(s) = layer else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        let v = match lower.as_str() {
            "border-box" => BackgroundBoxVal::BorderBox,
            "padding-box" => BackgroundBoxVal::PaddingBox,
            "content-box" => BackgroundBoxVal::ContentBox,
            "text" if allow_text => BackgroundBoxVal::Text,
            _ => return None,
        };
        if first.is_none() {
            first = Some(v);
        }
        texts.push(lower);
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
    let (x_val, y_val) = normalize_position_1_or_2(items)?;
    let (_, xt) = eval_single_bg_position_axis(&x_val, calc_ctx)?;
    let (_, yt) = eval_single_bg_position_axis(&y_val, calc_ctx)?;
    Some(format!("{xt} {yt}"))
}
