//! 背景图层（`background-image` / `position` / `repeat` / `origin` / `clip` / `attachment`）与 `object-position` 求值辅助。

use std::borrow::Cow;
use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, clamp_css_angle_deg, clamp_css_percent, css_clamp_f64,
    eval_angle_percentage_qty, eval_css_qty, eval_length_px, format_css_number, format_css_px,
    format_length_percentage, format_px_percent_text,
};
use super::capability_calc::{is_resolution_unit, space_items};
use super::capability_images::{
    is_valid_conic_gradient_prelude, is_valid_linear_gradient_prelude,
    is_valid_radial_gradient_prelude,
};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{
    BackgroundAttachmentVal, BackgroundBoxVal, BackgroundRepeatVal, BlendModeVal, CursorVal,
    FontStyleVal,
};
use super::resolve_apply_eval::{eval_lp, format_lp_text};
use super::resolve_current_color_compound::{
    CompiledColorSlot, CompiledGradientLayer, CompiledGradientStop, CompiledImageLayer,
    CompiledImageSetOption,
};
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::serialize_css_value_raw;
use super::shorthand_bg_font::normalize_position_strict;
use super::types::{DeferredMathNode, FixedPercent, FixedPx, LengthPercentage, MathLengthId};

pub(crate) fn eval_single_image_fn(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(String, Option<CompiledImageLayer>)> {
    let CssValue::Function { name, args } = value else {
        return None;
    };
    let lower = name.to_ascii_lowercase();
    if lower == "url" {
        return Some((serialize_css_value_raw(value), None));
    }
    if lower == "image-set" {
        return eval_image_set_inner(args, ctx, color_ctx, true);
    }
    let canon_fn: &'static str = match lower.as_str() {
        "linear-gradient" => "linear-gradient",
        "repeating-linear-gradient" => "repeating-linear-gradient",
        "radial-gradient" => "radial-gradient",
        "repeating-radial-gradient" => "repeating-radial-gradient",
        "conic-gradient" => "conic-gradient",
        "repeating-conic-gradient" => "repeating-conic-gradient",
        _ => return None,
    };
    let is_linear = matches!(canon_fn, "linear-gradient" | "repeating-linear-gradient");
    let is_radial = matches!(canon_fn, "radial-gradient" | "repeating-radial-gradient");
    let is_conic = matches!(canon_fn, "conic-gradient" | "repeating-conic-gradient");
    if args.is_empty() {
        return None;
    }
    let has_prelude = args.len() >= 2
        && ((is_linear && is_valid_linear_gradient_prelude(&args[0], true))
            || (is_radial && is_valid_radial_gradient_prelude(&args[0], true))
            || (is_conic && is_valid_conic_gradient_prelude(&args[0], true)));
    let stop_start = usize::from(has_prelude);
    let stop_args = &args[stop_start..];
    if stop_args.is_empty() {
        return None;
    }
    let mut stop_parts = Vec::with_capacity(stop_args.len());
    let mut tmpl_stops = Vec::with_capacity(stop_args.len());
    let mut all_legacy_stops = true;
    let mut has_cc_stop = false;
    let mut prev_was_hint = false;
    for (rel_idx, arg) in stop_args.iter().enumerate() {
        let can_be_hint = rel_idx > 0 && rel_idx + 1 < stop_args.len() && !prev_was_hint;
        if let Some((stop_txts, compiled_stops, is_legacy, stop_has_cc)) =
            format_gradient_stop(arg, ctx, color_ctx, is_conic)
        {
            if !is_legacy {
                all_legacy_stops = false;
            }
            if stop_has_cc {
                has_cc_stop = true;
            }
            tmpl_stops.extend(compiled_stops);
            stop_parts.extend(stop_txts);
            prev_was_hint = false;
        } else if can_be_hint && let Some(hint_txt) = format_gradient_hint(arg, ctx, is_conic) {
            tmpl_stops.push(CompiledGradientStop::Hint(
                hint_txt.clone().into_boxed_str(),
            ));
            stop_parts.push(hint_txt);
            prev_was_hint = true;
        } else {
            return None;
        }
    }
    let (geom_prelude, explicit_interp) = if has_prelude {
        split_gradient_prelude(&args[0], ctx, is_linear, is_radial, is_conic)
    } else {
        (String::new(), None)
    };
    let mut resolved_prelude = geom_prelude.clone();
    if let Some((ref space, ref hue_method)) = explicit_interp {
        let default_space = if all_legacy_stops { "srgb" } else { "oklab" };
        if space != default_space || hue_method.is_some() {
            if !resolved_prelude.is_empty() {
                resolved_prelude.push(' ');
            }
            resolved_prelude.push_str("in ");
            resolved_prelude.push_str(space);
            if let Some(m) = hue_method {
                resolved_prelude.push(' ');
                resolved_prelude.push_str(m);
                resolved_prelude.push_str(" hue");
            }
        }
    }
    let mut parts =
        Vec::with_capacity(stop_parts.len() + usize::from(!resolved_prelude.is_empty()));
    if !resolved_prelude.is_empty() {
        parts.push(resolved_prelude);
    }
    parts.extend(stop_parts);
    let resolved = format!("{canon_fn}({})", parts.join(", "));
    let tmpl = has_cc_stop.then(|| {
        CompiledImageLayer::Gradient(Box::new(CompiledGradientLayer {
            fn_name: canon_fn,
            geom_prelude: geom_prelude.into_boxed_str(),
            explicit_interp_css: explicit_interp
                .map(|(sp, hue)| (sp.into_boxed_str(), hue.map(String::into_boxed_str))),
            stops: tmpl_stops.into_boxed_slice(),
        }))
    });
    Some((resolved, tmpl))
}

fn eval_image_set_inner(
    args: &[CssValue],
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    allow_gradients: bool,
) -> Option<(String, Option<CompiledImageLayer>)> {
    if args.is_empty() {
        return None;
    }
    let mut rendered = Vec::with_capacity(args.len());
    let mut tmpl_opts = Vec::with_capacity(args.len());
    let mut has_cc = false;
    for opt in args {
        let items = space_items(opt)?;
        let (src, rest) = items.split_first()?;
        let (src_txt, src_tmpl) = match src {
            CssValue::String(s) => (format!("url({})", escape_css_string_literal(s)), None),
            CssValue::Function { name, .. } if name.eq_ignore_ascii_case("url") => {
                (serialize_css_value_raw(src), None)
            }
            CssValue::Function { name, .. }
                if allow_gradients && !name.eq_ignore_ascii_case("image-set") =>
            {
                eval_single_image_fn(src, ctx, color_ctx)?
            }
            _ => return None,
        };
        if src_tmpl.is_some() {
            has_cc = true;
        }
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
        let suffix = if let Some(ty) = type_txt {
            format!("{res} {ty}")
        } else {
            res
        };
        rendered.push(format!("{src_txt} {suffix}"));
        let t_src =
            src_tmpl.unwrap_or_else(|| CompiledImageLayer::Static(src_txt.into_boxed_str()));
        tmpl_opts.push(CompiledImageSetOption {
            src: t_src,
            suffix_css: suffix.into_boxed_str(),
        });
    }
    Some((
        format!("image-set({})", rendered.join(", ")),
        has_cc.then(|| CompiledImageLayer::ImageSet(tmpl_opts.into_boxed_slice())),
    ))
}

fn eval_single_background_image(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(String, Option<CompiledImageLayer>)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some(("none".to_owned(), None));
    }
    eval_single_image_fn(value, ctx, color_ctx)
}

pub(crate) type EvaluatedBackgroundImage =
    (Option<Arc<str>>, String, Option<Box<[CompiledImageLayer]>>);

pub(crate) fn eval_background_image(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<EvaluatedBackgroundImage> {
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
    let mut tmpl_layers = Vec::with_capacity(layers.len());
    let mut has_cc = false;
    for layer in layers {
        let (r, t) = eval_single_background_image(layer, ctx, color_ctx)?;
        if let Some(ts) = t {
            has_cc = true;
            tmpl_layers.push(ts);
        } else if r == "none" {
            tmpl_layers.push(CompiledImageLayer::NoneKeyword);
        } else {
            tmpl_layers.push(CompiledImageLayer::Static(r.clone().into_boxed_str()));
        }
        rendered.push(r);
    }
    if rendered.len() == 1 && rendered[0] == "none" {
        return Some((None, "none".to_owned(), None));
    }
    let txt = rendered.join(", ");
    let tmpl = has_cc.then(|| tmpl_layers.into_boxed_slice());
    Some((Some(Arc::from(txt.as_str())), txt, tmpl))
}

fn extract_gradient_interp_clause(
    items: &[CssValue],
) -> (&[CssValue], Option<(String, Option<String>)>) {
    let normalize_interp_space = |sp: &str| {
        let lower = sp.to_ascii_lowercase();
        if lower == "xyz" {
            "xyz-d65".to_owned()
        } else {
            lower
        }
    };
    let parse_interp = |slice: &[CssValue]| -> Option<(String, Option<String>)> {
        match slice {
            [CssValue::Ident(in_kw), CssValue::Ident(sp)] if in_kw.eq_ignore_ascii_case("in") => {
                Some((normalize_interp_space(sp), None))
            }
            [
                CssValue::Ident(in_kw),
                CssValue::Ident(sp),
                CssValue::Ident(method),
                CssValue::Ident(hue_kw),
            ] if in_kw.eq_ignore_ascii_case("in") && hue_kw.eq_ignore_ascii_case("hue") => {
                let m = method.to_ascii_lowercase();
                let kept_m = (m != "shorter").then_some(m);
                Some((normalize_interp_space(sp), kept_m))
            }
            _ => None,
        }
    };
    if items
        .first()
        .is_some_and(|it| matches!(it, CssValue::Ident(s) if s.eq_ignore_ascii_case("in")))
    {
        if items.len() >= 4
            && let Some(interp) = parse_interp(&items[..4])
        {
            return (&items[4..], Some(interp));
        }
        if items.len() >= 2
            && let Some(interp) = parse_interp(&items[..2])
        {
            return (&items[2..], Some(interp));
        }
    }
    if let Some(in_idx) = items
        .iter()
        .position(|it| matches!(it, CssValue::Ident(s) if s.eq_ignore_ascii_case("in")))
        && let Some(interp) = parse_interp(&items[in_idx..])
    {
        return (&items[..in_idx], Some(interp));
    }
    (items, None)
}

fn split_gradient_prelude(
    arg: &CssValue,
    ctx: &CalcContext,
    is_linear: bool,
    is_radial: bool,
    is_conic: bool,
) -> (String, Option<(String, Option<String>)>) {
    let items = match arg {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (geom_items, interp) = extract_gradient_interp_clause(items);
    let mut out = Vec::new();
    if is_linear {
        let is_default_bottom = match geom_items {
            [CssValue::Ident(to_kw), CssValue::Ident(side)] => {
                to_kw.eq_ignore_ascii_case("to") && side.eq_ignore_ascii_case("bottom")
            }
            [single] => {
                matches!(eval_css_qty(single, ctx), Some(EvalQty::Deg(d)) if (d - 180.0).abs() < 1e-9)
            }
            _ => false,
        };
        if !is_default_bottom {
            if let [
                CssValue::Ident(to_kw),
                CssValue::Ident(side1),
                CssValue::Ident(side2),
            ] = geom_items
                && to_kw.eq_ignore_ascii_case("to")
            {
                let a = side1.to_ascii_lowercase();
                let b = side2.to_ascii_lowercase();
                let (first, second) = if matches!(a.as_str(), "top" | "bottom")
                    && matches!(b.as_str(), "left" | "right")
                {
                    (b, a)
                } else {
                    (a, b)
                };
                out.push("to".to_owned());
                out.push(first);
                out.push(second);
            } else {
                for item in geom_items {
                    let formatted = match item {
                        CssValue::Number(n) if *n == 0.0 => "0deg".to_owned(),
                        CssValue::Dimension { .. } | CssValue::Calc(_) => {
                            match eval_css_qty(item, ctx) {
                                Some(EvalQty::Deg(d)) => {
                                    format!("{}deg", format_css_number(clamp_css_angle_deg(d)))
                                }
                                Some(EvalQty::Px(px)) => format_css_px(px),
                                Some(EvalQty::Percent(p)) => format!("{}%", format_css_number(p)),
                                _ => serialize_css_value_raw(item).to_ascii_lowercase(),
                            }
                        }
                        other => serialize_css_value_raw(other).to_ascii_lowercase(),
                    };
                    out.push(formatted);
                }
            }
        }
    } else if is_radial || is_conic {
        let at_idx = geom_items
            .iter()
            .position(|it| matches!(it, CssValue::Ident(s) if s.eq_ignore_ascii_case("at")));
        let (head, pos_part) = match at_idx {
            Some(idx) => (&geom_items[..idx], Some(&geom_items[idx + 1..])),
            None => (geom_items, None),
        };
        if is_conic {
            if let [CssValue::Ident(from_kw), ang] = head
                && from_kw.eq_ignore_ascii_case("from")
            {
                let deg = match ang {
                    CssValue::Number(n) if *n == 0.0 => Some(0.0),
                    _ => match eval_css_qty(ang, ctx) {
                        Some(EvalQty::Deg(d)) => Some(clamp_css_angle_deg(d)),
                        _ => None,
                    },
                };
                match deg {
                    Some(d) if d.is_nan() || d.abs() < 1e-9 => {}
                    Some(d) => {
                        out.push("from".to_owned());
                        out.push(format!("{}deg", format_css_number(d)));
                    }
                    None => {
                        out.push("from".to_owned());
                        out.push(serialize_css_value_raw(ang).to_ascii_lowercase());
                    }
                }
            }
        } else {
            let mut shape: Option<String> = None;
            let mut extent: Option<String> = None;
            let mut radii: Vec<String> = Vec::new();
            for item in head {
                if let CssValue::Ident(s) = item {
                    let lower = s.to_ascii_lowercase();
                    match lower.as_str() {
                        "circle" | "ellipse" => shape = Some(lower),
                        "closest-side" | "closest-corner" | "farthest-side" | "farthest-corner" => {
                            extent = Some(lower);
                        }
                        _ => radii.push(lower),
                    }
                } else if let Some(txt) = format_lp_text(item, ctx, true) {
                    radii.push(txt);
                } else {
                    radii.push(serialize_css_value_raw(item).to_ascii_lowercase());
                }
            }
            if !radii.is_empty() {
                out.extend(radii);
            } else {
                if let Some(sh) = shape
                    && sh != "ellipse"
                {
                    out.push(sh);
                }
                if let Some(ex) = extent
                    && ex != "farthest-corner"
                {
                    out.push(ex);
                }
            }
        }
        if let Some(pos) = pos_part
            && let Some((x_val, y_val)) = normalize_position_strict(pos)
            && let (Some(xt), Some(yt)) = (
                format_single_bg_position_axis(&x_val, ctx, true),
                format_single_bg_position_axis(&y_val, ctx, false),
            )
            && !(xt == "50%" && yt == "50%")
        {
            out.push("at".to_owned());
            out.push(xt);
            out.push(yt);
        }
    }
    (out.join(" "), interp)
}

fn format_gradient_stop_pos(pos: &CssValue, ctx: &CalcContext, is_conic: bool) -> Option<String> {
    if is_conic {
        match eval_angle_percentage_qty(pos, ctx)? {
            EvalQty::Deg(d) => Some(format!("{}deg", format_css_number(clamp_css_angle_deg(d)))),
            EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
            _ => None,
        }
    } else {
        format_lp_text(pos, ctx, false)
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
) -> Option<(Vec<String>, Vec<CompiledGradientStop>, bool, bool)> {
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
    let color_val = items.first()?;
    let color = eval_css_color(color_val, color_ctx)?;
    let (color_slot, has_cc) = CompiledColorSlot::compile(color_val, color, color_ctx);
    let is_legacy = color.is_legacy_srgb_serialization();
    let color_css = color.to_css_string();
    // CSS Images 4：双位置色标（`color pos1 pos2`）计算值展开为相邻同色双色标（`color pos1, color pos2`）。
    if items.len() == 3 {
        let p1 = format_gradient_stop_pos(&items[1], ctx, is_conic)?;
        let p2 = format_gradient_stop_pos(&items[2], ctx, is_conic)?;
        let out = vec![format!("{color_css} {p1}"), format!("{color_css} {p2}")];
        let tmpl = vec![
            CompiledGradientStop::Color {
                color: color_slot.clone(),
                pos_suffix: format!(" {p1}").into_boxed_str(),
            },
            CompiledGradientStop::Color {
                color: color_slot,
                pos_suffix: format!(" {p2}").into_boxed_str(),
            },
        ];
        return Some((out, tmpl, is_legacy, has_cc));
    }
    let mut pos_suffix = String::new();
    if let Some(pos) = items.get(1) {
        let ptxt = format_gradient_stop_pos(pos, ctx, is_conic)?;
        pos_suffix.push(' ');
        pos_suffix.push_str(&ptxt);
    }
    let out = vec![format!("{color_css}{pos_suffix}")];
    let tmpl = vec![CompiledGradientStop::Color {
        color: color_slot,
        pos_suffix: pos_suffix.into_boxed_str(),
    }];
    Some((out, tmpl, is_legacy, has_cc))
}

/// 零驻留格式化单轴 `<position>` 分量（供渐变 `at`、`object-position`、`mask-position` 与 `clip-path` 复用）。
pub(crate) fn format_single_bg_position_axis(
    value: &CssValue,
    ctx: &CalcContext,
    is_x_axis: bool,
) -> Option<String> {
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
            Some(format!("{}%", format_css_number(pct)))
        }
        [single] => format_lp_text(single, ctx, false),
        [CssValue::Ident(edge), offset] => {
            let lower = edge.to_ascii_lowercase();
            if lower == start_kw {
                format_lp_text(offset, ctx, false)
            } else if lower == end_kw {
                let is_calc = matches!(offset, CssValue::Calc(_));
                match eval_css_qty(offset, ctx)? {
                    EvalQty::Px(v) => Some(format_px_percent_text(-v, 100.0, false)),
                    EvalQty::Number(0.0) if !is_calc => Some("100%".to_owned()),
                    EvalQty::Percent(p) => Some(format!(
                        "{}%",
                        format_css_number(clamp_css_percent(100.0 - p, false))
                    )),
                    EvalQty::PxPercent { px, pct } => {
                        Some(format_px_percent_text(-px, 100.0 - pct, false))
                    }
                    EvalQty::DeferredMath(inner) => Some(
                        DeferredMathNode::Sub(
                            Box::new(DeferredMathNode::Percent(FixedPercent::HUNDRED)),
                            Box::new(inner),
                        )
                        .to_css_string(),
                    ),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(super) fn eval_single_bg_position_axis(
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
    let xt = format_single_bg_position_axis(&x_val, calc_ctx, true)?;
    let yt = format_single_bg_position_axis(&y_val, calc_ctx, false)?;
    Some(format!("{xt} {yt}"))
}

pub(crate) struct ParsedBlendModes {
    pub(crate) first: BlendModeVal,
    pub(crate) multi: Option<std::sync::Arc<[BlendModeVal]>>,
    pub(crate) text: String,
}

pub(crate) fn eval_blend_mode_list(
    value: &CssValue,
    allow_comma: bool,
    allow_plus_lighter: bool,
) -> Option<ParsedBlendModes> {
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
    let mut modes = Vec::with_capacity(layers.len());
    let mut texts = Vec::with_capacity(layers.len());
    for layer in layers {
        let CssValue::Ident(s) = layer else {
            return None;
        };
        let mode = BlendModeVal::from_css(s, allow_plus_lighter)?;
        modes.push(mode);
        texts.push(mode.as_css_str());
    }
    let first = *modes.first()?;
    let multi =
        (modes.len() > 1 && modes.iter().any(|&m| m != first)).then(|| std::sync::Arc::from(modes));
    Some(ParsedBlendModes {
        first,
        multi,
        text: texts.join(", "),
    })
}

pub(crate) fn eval_font_style(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<(FontStyleVal, i16, String)> {
    match value {
        CssValue::Ident(s) => {
            let lower = s.to_ascii_lowercase();
            let val = match lower.as_str() {
                "normal" => FontStyleVal::Normal,
                "italic" => FontStyleVal::Italic,
                "oblique" => FontStyleVal::Oblique,
                _ => return None,
            };
            Some((val, 0, lower))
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
                return Some((FontStyleVal::Normal, 0, "normal".to_owned()));
            }
            let rounded = (deg * 100.0).round() as i16;
            let cdeg = if rounded == 0 {
                if deg > 0.0 { 1 } else { -1 }
            } else {
                rounded
            };
            Some((
                FontStyleVal::Oblique,
                cdeg,
                format!("oblique {}deg", format_css_number(deg)),
            ))
        }
        _ => None,
    }
}

/// 求值并规范化 `cursor`（含 `url()` / `image-set()` 与可选热点坐标 `x y` 列表）。
pub(crate) fn eval_cursor_value(
    value: &CssValue,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    need_text: bool,
) -> Option<(CursorVal, Cow<'static, str>)> {
    let entries: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (last, prefix) = entries.split_last()?;
    let CssValue::Ident(kw) = last else {
        return None;
    };
    let lower: Cow<'_, str> = if kw.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(kw.to_ascii_lowercase())
    } else {
        Cow::Borrowed(kw.as_str())
    };
    let (cursor, canon): (CursorVal, &'static str) = match lower.as_ref() {
        "auto" => (CursorVal::Auto, "auto"),
        "default" => (CursorVal::Default, "default"),
        "none" => (CursorVal::None, "none"),
        "context-menu" => (CursorVal::ContextMenu, "context-menu"),
        "help" => (CursorVal::Help, "help"),
        "pointer" => (CursorVal::Pointer, "pointer"),
        "progress" => (CursorVal::Progress, "progress"),
        "wait" => (CursorVal::Wait, "wait"),
        "cell" => (CursorVal::Cell, "cell"),
        "crosshair" => (CursorVal::Crosshair, "crosshair"),
        "text" => (CursorVal::Text, "text"),
        "vertical-text" => (CursorVal::VerticalText, "vertical-text"),
        "alias" => (CursorVal::Alias, "alias"),
        "copy" => (CursorVal::Copy, "copy"),
        "move" => (CursorVal::Move, "move"),
        "no-drop" => (CursorVal::NoDrop, "no-drop"),
        "not-allowed" => (CursorVal::NotAllowed, "not-allowed"),
        "grab" => (CursorVal::Grab, "grab"),
        "grabbing" => (CursorVal::Grabbing, "grabbing"),
        "all-scroll" => (CursorVal::AllScroll, "all-scroll"),
        "col-resize" => (CursorVal::ColResize, "col-resize"),
        "row-resize" => (CursorVal::RowResize, "row-resize"),
        "n-resize" => (CursorVal::NResize, "n-resize"),
        "e-resize" => (CursorVal::EResize, "e-resize"),
        "s-resize" => (CursorVal::SResize, "s-resize"),
        "w-resize" => (CursorVal::WResize, "w-resize"),
        "ne-resize" => (CursorVal::NeResize, "ne-resize"),
        "nw-resize" => (CursorVal::NwResize, "nw-resize"),
        "se-resize" => (CursorVal::SeResize, "se-resize"),
        "sw-resize" => (CursorVal::SwResize, "sw-resize"),
        "ew-resize" => (CursorVal::EwResize, "ew-resize"),
        "ns-resize" => (CursorVal::NsResize, "ns-resize"),
        "nesw-resize" => (CursorVal::NeswResize, "nesw-resize"),
        "nwse-resize" => (CursorVal::NwseResize, "nwse-resize"),
        "zoom-in" => (CursorVal::ZoomIn, "zoom-in"),
        "zoom-out" => (CursorVal::ZoomOut, "zoom-out"),
        _ => return None,
    };
    if prefix.is_empty() {
        return Some((cursor, Cow::Borrowed(canon)));
    }
    let eval_hotspot = |h: &CssValue| -> Option<i32> {
        let v = eval_css_qty(h, calc_ctx)?.to_number()?;
        if v.is_nan() {
            Some(0)
        } else if v.is_infinite() {
            Some(if v.is_sign_positive() {
                i32::MAX
            } else {
                i32::MIN
            })
        } else {
            Some(v.trunc().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
        }
    };
    let mut parts = if need_text {
        Vec::with_capacity(entries.len())
    } else {
        Vec::new()
    };
    for entry in prefix {
        let items = space_items(entry)?;
        let img_txt = match items.first()? {
            CssValue::Function { name, args }
                if name.eq_ignore_ascii_case("url") && !args.is_empty() =>
            {
                serialize_css_value_raw(&items[0])
            }
            CssValue::Function { name, args } if name.eq_ignore_ascii_case("image-set") => {
                eval_image_set_inner(args, calc_ctx, color_ctx, false)?.0
            }
            _ => return None,
        };
        match items {
            [_] => {
                if need_text {
                    parts.push(img_txt);
                }
            }
            [_, x, y] => {
                let hx = eval_hotspot(x)?;
                let hy = eval_hotspot(y)?;
                if need_text {
                    parts.push(format!("{img_txt} {hx} {hy}"));
                }
            }
            _ => return None,
        }
    }
    if need_text {
        parts.push(canon.to_owned());
        Some((cursor, Cow::Owned(parts.join(", "))))
    } else {
        Some((cursor, Cow::Borrowed("")))
    }
}

/// 求值并规范化 `background-size` / `mask-size`（非负长度/百分比钳制及单值补 `auto`）。
pub(crate) fn eval_background_or_mask_size(
    value: &CssValue,
    calc_ctx: &CalcContext,
) -> Option<String> {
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
    let eval_dim = |v: &CssValue| -> Option<String> {
        if matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
            Some("auto".to_owned())
        } else {
            format_lp_text(v, calc_ctx, true)
        }
    };
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        let items = space_items(layer)?;
        match items {
            [CssValue::Ident(s)]
                if s.eq_ignore_ascii_case("cover") || s.eq_ignore_ascii_case("contain") =>
            {
                out.push(s.to_ascii_lowercase());
            }
            [single] => {
                let w = eval_dim(single)?;
                if w == "auto" {
                    out.push("auto".to_owned());
                } else {
                    out.push(format!("{w} auto"));
                }
            }
            [first, second] => {
                let w = eval_dim(first)?;
                let h = eval_dim(second)?;
                if w == "auto" && h == "auto" {
                    out.push("auto".to_owned());
                } else {
                    out.push(format!("{w} {h}"));
                }
            }
            _ => return None,
        }
    }
    Some(out.join(", "))
}

fn eval_non_neg_px(value: &CssValue, calc_ctx: &CalcContext) -> Option<String> {
    let is_calc = matches!(value, CssValue::Calc(_));
    let px = eval_length_px(value, calc_ctx)?;
    if !is_calc && px < 0.0 {
        return None;
    }
    Some(format_css_px(if px.is_nan() { 0.0 } else { px.max(0.0) }))
}

/// 求值非负 `<length>` 或 `auto`（用于 `column-width` / `column-height`）。
pub(crate) fn eval_non_neg_len_or_auto(value: &CssValue, calc_ctx: &CalcContext) -> Option<String> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
        return Some("auto".to_owned());
    }
    eval_non_neg_px(value, calc_ctx)
}

/// 求值 `border-spacing`（1 或 2 个非负 `<length>`，单值省略重复项）。
pub(crate) fn eval_border_spacing(value: &CssValue, calc_ctx: &CalcContext) -> Option<String> {
    let items = space_items(value)?;
    match items {
        [single] => eval_non_neg_px(single, calc_ctx),
        [a, b] => {
            let x = eval_non_neg_px(a, calc_ctx)?;
            let y = eval_non_neg_px(b, calc_ctx)?;
            if x == y {
                Some(x)
            } else {
                Some(format!("{x} {y}"))
            }
        }
        _ => None,
    }
}

/// 求值 `zoom`（`<number>` 或 `<percentage>`；正无穷按 Chrome 158 序列化为 `infinity`，
/// 非正值、`NaN` 与负无穷规范化为 `1`）。
pub(crate) fn eval_zoom(value: &CssValue, calc_ctx: &CalcContext) -> Option<String> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal")) {
        return Some("1".to_owned());
    }
    let is_calc = matches!(value, CssValue::Calc(_));
    let factor = match eval_css_qty(value, calc_ctx)? {
        EvalQty::Number(n) => {
            if !is_calc && n < 0.0 {
                return None;
            }
            n
        }
        EvalQty::Percent(p) => {
            if !is_calc && p < 0.0 {
                return None;
            }
            p / 100.0
        }
        _ => return None,
    };
    if factor.is_infinite() && factor.is_sign_positive() {
        Some("infinity".to_owned())
    } else if !factor.is_finite() || factor <= 0.0 {
        Some("1".to_owned())
    } else {
        Some(format_css_number(factor))
    }
}

/// 求值逗号分隔的 `mask-position` 位置列表，将关键字按 Chrome 158 规范化为 `<x> <y>`。
pub(crate) fn eval_mask_position(value: &CssValue, calc_ctx: &CalcContext) -> Option<String> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        let items = space_items(layer)?;
        let (x_val, y_val) = normalize_position_strict(items)?;
        let xt = format_single_bg_position_axis(&x_val, calc_ctx, true)?;
        let yt = format_single_bg_position_axis(&y_val, calc_ctx, false)?;
        out.push(format!("{xt} {yt}"));
    }
    Some(out.join(", "))
}
