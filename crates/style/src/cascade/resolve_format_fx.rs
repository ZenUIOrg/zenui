//! `clip-path`、`animation-timeline`、`animation-range-*`、`transform`、`contain`、`vertical-align`
//! 与纯关键字长手属性的规范 CSS 计算值序列化。
//!
//! 统一按浏览器计算值规则将 CSS 关键字规范为小写、将长度槽位中的无单位 `0` 规范为 `0px`、
//! 将角度槽位中的无单位 `0` 规范为 `0deg`，同时严格保留 `<dashed-ident>`、`<string>`、
//! `url()` 以及纯数值槽位（如 `scale(0)`、`matrix(...)`）的原样格式与大小写。

use zenui_css::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, clamp_css_percent, eval_angle_deg_f64, eval_css_qty, format_css_number,
    format_px_percent_text,
};
use super::resolve_apply_bg::format_single_bg_position_axis;
use super::resolve_apply_eval::{format_lp_text, format_value_with_lengths};
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::serialize_css_value_raw;
use super::shorthand_bg_font::normalize_position_strict;

fn space_items(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    }
}

fn comma_items(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    }
}

/// 规范化纯 CSS 关键字长手（含空格与逗号分隔列表），递归将标识符转为 ASCII 小写。
pub(crate) fn format_keyword_value(value: &CssValue) -> String {
    match value {
        CssValue::Ident(s) => s.to_ascii_lowercase(),
        CssValue::List { separator, items } => {
            let sep = match separator {
                ListSeparator::Space => " ",
                ListSeparator::Comma => ", ",
            };
            items
                .iter()
                .map(format_keyword_value)
                .collect::<Vec<_>>()
                .join(sep)
        }
        other => serialize_css_value_raw(other),
    }
}

/// 规范化 `contain` 计算值（按 `size|inline-size layout style paint` 规范序输出，并折叠 `content` / `strict`）。
pub(crate) fn format_contain_value(value: &CssValue) -> String {
    let items = space_items(value);
    if let [CssValue::Ident(s)] = items {
        let lower = s.to_ascii_lowercase();
        if matches!(lower.as_str(), "none" | "strict" | "content") {
            return lower;
        }
    }
    let mut size = false;
    let mut inline_size = false;
    let mut layout = false;
    let mut style = false;
    let mut paint = false;
    for item in items {
        if let CssValue::Ident(s) = item {
            match s.to_ascii_lowercase().as_str() {
                "size" => size = true,
                "inline-size" => inline_size = true,
                "layout" => layout = true,
                "style" => style = true,
                "paint" => paint = true,
                _ => return format_keyword_value(value),
            }
        } else {
            return format_keyword_value(value);
        }
    }
    if size && layout && style && paint {
        return "strict".to_owned();
    }
    if !size && !inline_size && layout && style && paint {
        return "content".to_owned();
    }
    let mut out = Vec::with_capacity(4);
    if size {
        out.push("size");
    } else if inline_size {
        out.push("inline-size");
    }
    if layout {
        out.push("layout");
    }
    if style {
        out.push("style");
    }
    if paint {
        out.push("paint");
    }
    if out.is_empty() {
        format_keyword_value(value)
    } else {
        out.join(" ")
    }
}

/// 规范化 `vertical-align`（关键字小写；无单位 `0` 与长度百分比规范为 `0px`/计算值）。
pub(crate) fn format_vertical_align(value: &CssValue, ctx: &CalcContext) -> String {
    if let CssValue::Ident(s) = value {
        return s.to_ascii_lowercase();
    }
    format_lp_text(value, ctx, false).unwrap_or_else(|| format_value_with_lengths(value, ctx))
}

/// 规范化 `animation-timeline`（保留 `<dashed-ident>` 大小写，规范 `scroll()`/`view()` 默认项省略与顺序）。
pub(crate) fn format_animation_timeline(value: &CssValue, ctx: &CalcContext) -> String {
    comma_items(value)
        .iter()
        .map(|item| format_single_animation_timeline(item, ctx))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_single_animation_timeline(item: &CssValue, ctx: &CalcContext) -> String {
    match item {
        CssValue::Ident(s) => {
            if s.starts_with("--") {
                s.clone()
            } else {
                s.to_ascii_lowercase()
            }
        }
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("scroll") => {
            let mut scroller: Option<String> = None;
            let mut axis: Option<String> = None;
            if let Some(first) = args.first()
                && !matches!(first, CssValue::Empty)
            {
                for p in space_items(first) {
                    if let CssValue::Ident(s) = p {
                        let lower = s.to_ascii_lowercase();
                        match lower.as_str() {
                            "nearest" | "root" | "self" => scroller = Some(lower),
                            "block" | "inline" | "x" | "y" => axis = Some(lower),
                            _ => {}
                        }
                    }
                }
            }
            let mut parts = Vec::with_capacity(2);
            if let Some(sc) = scroller
                && sc != "nearest"
            {
                parts.push(sc);
            }
            if let Some(ax) = axis
                && ax != "block"
            {
                parts.push(ax);
            }
            format!("scroll({})", parts.join(" "))
        }
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("view") => {
            let mut axis: Option<String> = None;
            let mut insets: Vec<String> = Vec::new();
            if let Some(first) = args.first()
                && !matches!(first, CssValue::Empty)
            {
                for p in space_items(first) {
                    if let CssValue::Ident(s) = p {
                        let lower = s.to_ascii_lowercase();
                        match lower.as_str() {
                            "block" | "inline" | "x" | "y" => axis = Some(lower),
                            "auto" => insets.push(lower),
                            _ => {}
                        }
                    } else if let Some(lp) = format_lp_text(p, ctx, false) {
                        insets.push(lp);
                    }
                }
            }
            if insets.len() == 2 && insets[0] == insets[1] {
                insets.pop();
            }
            if insets.len() == 1 && insets[0] == "auto" {
                insets.clear();
            }
            let mut parts = Vec::with_capacity(3);
            if let Some(ax) = axis
                && ax != "block"
            {
                parts.push(ax);
            }
            parts.extend(insets);
            format!("view({})", parts.join(" "))
        }
        other => format_value_with_lengths(other, ctx),
    }
}

/// 规范化 `animation-range-start` / `animation-range-end`（范围关键字小写，`0` -> `0px`，省略默认 `0%`/`100%`）。
pub(crate) fn format_animation_range(value: &CssValue, ctx: &CalcContext, is_end: bool) -> String {
    comma_items(value)
        .iter()
        .map(|item| {
            let parts = space_items(item);
            match parts {
                [CssValue::Ident(kw)] => kw.to_ascii_lowercase(),
                [CssValue::Ident(name), offset] => {
                    let lower_name = name.to_ascii_lowercase();
                    let off = format_lp_text(offset, ctx, false)
                        .unwrap_or_else(|| format_value_with_lengths(offset, ctx));
                    if (!is_end && off == "0%") || (is_end && off == "100%") {
                        lower_name
                    } else {
                        format!("{lower_name} {off}")
                    }
                }
                [single] => format_lp_text(single, ctx, false)
                    .unwrap_or_else(|| format_value_with_lengths(single, ctx)),
                _ => format_value_with_lengths(item, ctx),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// 规范化 `clip-path` 计算值（支持 `none`、`url()`、`<geometry-box>` 与全部 `<basic-shape>`）。
pub(crate) fn format_clip_path(value: &CssValue, ctx: &CalcContext) -> String {
    match value {
        CssValue::Ident(s) => s.to_ascii_lowercase(),
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
            if let Some(CssValue::String(u)) = args.first() {
                format!("url({})", escape_css_string_literal(u))
            } else {
                serialize_css_value_raw(value)
            }
        }
        _ => {
            let items = space_items(value);
            let mut shape: Option<String> = None;
            let mut gbox: Option<String> = None;
            for item in items {
                if let CssValue::Ident(s) = item {
                    gbox = Some(s.to_ascii_lowercase());
                } else if let CssValue::Function { name, args } = item {
                    shape = Some(format_basic_shape_fn(name, args, ctx));
                }
            }
            match (shape, gbox) {
                (Some(sh), Some(b)) if b != "border-box" => format!("{sh} {b}"),
                (Some(sh), _) => sh,
                (None, Some(b)) => b,
                (None, None) => format_value_with_lengths(value, ctx),
            }
        }
    }
}

fn simplify_box_4(mut vals: Vec<String>) -> Vec<String> {
    if vals.len() == 4 && vals[3] == vals[1] {
        vals.pop();
    }
    if vals.len() == 3 && vals[2] == vals[0] {
        vals.pop();
    }
    if vals.len() == 2 && vals[1] == vals[0] {
        vals.pop();
    }
    vals
}

fn format_round_clause(round_items: &[CssValue], ctx: &CalcContext) -> Option<String> {
    let slash_pos = round_items
        .iter()
        .position(|v| matches!(v, CssValue::Delim('/')));
    let fmt_list = |slice: &[CssValue]| -> Vec<String> {
        let vals: Vec<String> = slice
            .iter()
            .map(|v| {
                format_lp_text(v, ctx, true).unwrap_or_else(|| format_value_with_lengths(v, ctx))
            })
            .collect();
        simplify_box_4(vals)
    };
    let (h, v_opt) = match slash_pos {
        Some(idx) => {
            let h = fmt_list(&round_items[..idx]);
            let v = fmt_list(&round_items[idx + 1..]);
            if v == h { (h, None) } else { (h, Some(v)) }
        }
        None => (fmt_list(round_items), None),
    };
    if v_opt.is_none() && h.len() == 1 && h[0] == "0px" {
        return None;
    }
    match v_opt {
        Some(v) => Some(format!("round {} / {}", h.join(" "), v.join(" "))),
        None => Some(format!("round {}", h.join(" "))),
    }
}

fn clamp_linear_px(px: f64, non_negative: bool) -> f64 {
    let max_px = f64::from(super::types::MAX_CSS_PX_VALUE);
    let clamped = if px.is_nan() {
        0.0
    } else if px.is_infinite() {
        if px.is_sign_positive() {
            max_px
        } else {
            -max_px
        }
    } else {
        px.clamp(-max_px, max_px)
    };
    if non_negative {
        clamped.max(0.0)
    } else {
        clamped
    }
}

fn extract_linear_px_pct(
    value: &CssValue,
    ctx: &CalcContext,
    non_negative: bool,
) -> Option<(f64, f64)> {
    let is_calc = matches!(value, CssValue::Calc(_));
    match eval_css_qty(value, ctx)? {
        EvalQty::Px(px) => Some((clamp_linear_px(px, non_negative), 0.0)),
        EvalQty::Number(0.0) if !is_calc => Some((0.0, 0.0)),
        EvalQty::Percent(pct) => Some((0.0, clamp_css_percent(pct, non_negative))),
        EvalQty::PxPercent { px, pct } => {
            if px.is_nan() || pct.is_nan() {
                return Some((0.0, 0.0));
            }
            // 混合 `px + %` 在计算值阶段保持未钳制的线性表达式，仅将各分量饱和至有限边界。
            Some((clamp_linear_px(px, false), clamp_css_percent(pct, false)))
        }
        _ => None,
    }
}

fn format_basic_shape_fn(name: &str, args: &[CssValue], ctx: &CalcContext) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "inset" => {
            let items = args
                .first()
                .filter(|v| !matches!(v, CssValue::Empty))
                .map_or(&[][..], space_items);
            let round_pos = items
                .iter()
                .position(|v| matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("round")));
            let (side_vals, round_vals) = match round_pos {
                Some(idx) => (&items[..idx], Some(&items[idx + 1..])),
                None => (items, None),
            };
            let sides = simplify_box_4(
                side_vals
                    .iter()
                    .map(|v| {
                        format_lp_text(v, ctx, false)
                            .unwrap_or_else(|| format_value_with_lengths(v, ctx))
                    })
                    .collect(),
            );
            let mut out = sides.join(" ");
            if let Some(r) = round_vals.and_then(|rv| format_round_clause(rv, ctx)) {
                out.push(' ');
                out.push_str(&r);
            }
            format!("inset({out})")
        }
        "xywh" | "rect" => {
            let items = args
                .first()
                .filter(|v| !matches!(v, CssValue::Empty))
                .map_or(&[][..], space_items);
            let round_pos = items
                .iter()
                .position(|v| matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("round")));
            let (geom_vals, round_vals) = match round_pos {
                Some(idx) => (&items[..idx], Some(&items[idx + 1..])),
                None => (items, None),
            };
            if geom_vals.len() == 4
                && let Some(inset_sides) = compute_rect_or_xywh_to_inset(&lower, geom_vals, ctx)
            {
                let mut out = simplify_box_4(inset_sides).join(" ");
                if let Some(r) = round_vals.and_then(|rv| format_round_clause(rv, ctx)) {
                    out.push(' ');
                    out.push_str(&r);
                }
                return format!("inset({out})");
            }
            let mut parts: Vec<String> = geom_vals
                .iter()
                .enumerate()
                .map(|(idx, v)| {
                    if let CssValue::Ident(s) = v {
                        s.to_ascii_lowercase()
                    } else {
                        let non_neg = lower == "xywh" && idx >= 2;
                        format_lp_text(v, ctx, non_neg)
                            .unwrap_or_else(|| format_value_with_lengths(v, ctx))
                    }
                })
                .collect();
            if let Some(r) = round_vals.and_then(|rv| format_round_clause(rv, ctx)) {
                parts.push(r);
            }
            format!("{lower}({})", parts.join(" "))
        }
        "circle" | "ellipse" => {
            let items = args
                .first()
                .filter(|v| !matches!(v, CssValue::Empty))
                .map_or(&[][..], space_items);
            let at_pos = items
                .iter()
                .position(|v| matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("at")));
            let (radii_vals, pos_vals) = match at_pos {
                Some(idx) => (&items[..idx], Some(&items[idx + 1..])),
                None => (items, None),
            };
            let mut parts = Vec::new();
            let fmt_rad = |v: &CssValue| -> String {
                if let CssValue::Ident(s) = v {
                    s.to_ascii_lowercase()
                } else {
                    format_lp_text(v, ctx, true)
                        .unwrap_or_else(|| format_value_with_lengths(v, ctx))
                }
            };
            if lower == "circle" {
                if let [r] = radii_vals {
                    let rf = fmt_rad(r);
                    if rf != "closest-side" {
                        parts.push(rf);
                    }
                }
            } else if let [rx, ry] = radii_vals {
                let rxf = fmt_rad(rx);
                let ryf = fmt_rad(ry);
                if !(rxf == "closest-side" && ryf == "closest-side") {
                    parts.push(rxf);
                    parts.push(ryf);
                }
            }
            if let Some(pos) = pos_vals
                && let Some((xv, yv)) = normalize_position_strict(pos)
                && let (Some(xt), Some(yt)) = (
                    format_single_bg_position_axis(&xv, ctx, true),
                    format_single_bg_position_axis(&yv, ctx, false),
                )
            {
                parts.push("at".to_owned());
                parts.push(xt);
                parts.push(yt);
            }
            format!("{lower}({})", parts.join(" "))
        }
        "polygon" => {
            let mut out = Vec::with_capacity(args.len());
            for (idx, arg) in args.iter().enumerate() {
                if idx == 0
                    && let CssValue::Ident(rule) = arg
                {
                    let rl = rule.to_ascii_lowercase();
                    if rl == "evenodd" {
                        out.push(rl);
                    }
                    continue;
                }
                let coords: Vec<String> = space_items(arg)
                    .iter()
                    .map(|c| {
                        format_lp_text(c, ctx, false)
                            .unwrap_or_else(|| format_value_with_lengths(c, ctx))
                    })
                    .collect();
                out.push(coords.join(" "));
            }
            format!("polygon({})", out.join(", "))
        }
        "path" => {
            let mut out = Vec::with_capacity(args.len());
            for (idx, arg) in args.iter().enumerate() {
                if idx == 0
                    && let CssValue::Ident(rule) = arg
                {
                    let rl = rule.to_ascii_lowercase();
                    if rl == "evenodd" {
                        out.push(rl);
                    }
                    continue;
                }
                if let CssValue::String(s) = arg {
                    out.push(escape_css_string_literal(s));
                } else {
                    out.push(serialize_css_value_raw(arg));
                }
            }
            format!("path({})", out.join(", "))
        }
        "shape" => {
            let mut out = Vec::with_capacity(args.len());
            for (idx, arg) in args.iter().enumerate() {
                let items = space_items(arg);
                let mut seg = Vec::with_capacity(items.len());
                let mut expect_angle = false;
                for (j, tok) in items.iter().enumerate() {
                    if idx == 0
                        && j == 0
                        && let CssValue::Ident(rule) = tok
                        && rule.eq_ignore_ascii_case("nonzero")
                    {
                        continue;
                    }
                    if expect_angle {
                        expect_angle = false;
                        seg.push(format_angle_arg(tok, ctx));
                        continue;
                    }
                    if let CssValue::Ident(s) = tok {
                        let ls = s.to_ascii_lowercase();
                        if ls == "rotate" {
                            expect_angle = true;
                        }
                        seg.push(ls);
                    } else if let Some(lp) = format_lp_text(tok, ctx, false) {
                        seg.push(lp);
                    } else {
                        seg.push(format_value_with_lengths(tok, ctx));
                    }
                }
                out.push(seg.join(" "));
            }
            format!("shape({})", out.join(", "))
        }
        _ => format_value_with_lengths(
            &CssValue::Function {
                name: name.to_owned(),
                args: args.to_vec(),
            },
            ctx,
        ),
    }
}

fn compute_rect_or_xywh_to_inset(
    kind: &str,
    geom: &[CssValue],
    ctx: &CalcContext,
) -> Option<Vec<String>> {
    if kind == "xywh" {
        let (x_px, x_pct) = extract_linear_px_pct(&geom[0], ctx, false)?;
        let (y_px, y_pct) = extract_linear_px_pct(&geom[1], ctx, false)?;
        let (w_px, w_pct) = extract_linear_px_pct(&geom[2], ctx, true)?;
        let (h_px, h_pct) = extract_linear_px_pct(&geom[3], ctx, true)?;
        let top = format_lp_text(&geom[1], ctx, false)?;
        let right = format_px_percent_text(-(x_px + w_px), 100.0 - (x_pct + w_pct), false);
        let bottom = format_px_percent_text(-(y_px + h_px), 100.0 - (y_pct + h_pct), false);
        let left = format_lp_text(&geom[0], ctx, false)?;
        Some(vec![top, right, bottom, left])
    } else {
        let is_auto =
            |v: &CssValue| matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto"));
        let top = if is_auto(&geom[0]) {
            "0%".to_owned()
        } else {
            format_lp_text(&geom[0], ctx, false)?
        };
        let right = if is_auto(&geom[1]) {
            "0%".to_owned()
        } else {
            let (r_px, r_pct) = extract_linear_px_pct(&geom[1], ctx, false)?;
            format_px_percent_text(-r_px, 100.0 - r_pct, false)
        };
        let bottom = if is_auto(&geom[2]) {
            "0%".to_owned()
        } else {
            let (b_px, b_pct) = extract_linear_px_pct(&geom[2], ctx, false)?;
            format_px_percent_text(-b_px, 100.0 - b_pct, false)
        };
        let left = if is_auto(&geom[3]) {
            "0%".to_owned()
        } else {
            format_lp_text(&geom[3], ctx, false)?
        };
        Some(vec![top, right, bottom, left])
    }
}

fn format_angle_arg(value: &CssValue, ctx: &CalcContext) -> String {
    if matches!(value, CssValue::Number(n) if *n == 0.0) {
        return "0deg".to_owned();
    }
    if let Some(deg) = eval_angle_deg_f64(value, ctx, true) {
        return format!("{}deg", format_css_number(deg));
    }
    format_value_with_lengths(value, ctx)
}

fn canonical_transform_fn(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "translatex" => "translateX".to_owned(),
        "translatey" => "translateY".to_owned(),
        "translatez" => "translateZ".to_owned(),
        "scalex" => "scaleX".to_owned(),
        "scaley" => "scaleY".to_owned(),
        "scalez" => "scaleZ".to_owned(),
        "rotatex" => "rotateX".to_owned(),
        "rotatey" => "rotateY".to_owned(),
        "rotatez" => "rotateZ".to_owned(),
        "skewx" => "skewX".to_owned(),
        "skewy" => "skewY".to_owned(),
        other => other.to_owned(),
    }
}

/// 规范化声明式 `transform` 列表：按函数参数槽位精准处理无单位 `0`（平移/透视 `0px`、旋转/倾斜 `0deg`、
/// 缩放/矩阵保持裸 `0`），并将函数名与 `perspective(none)` 关键字规范化。
pub(crate) fn format_transform_list(value: &CssValue, ctx: &CalcContext) -> String {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return "none".to_owned();
    }
    space_items(value)
        .iter()
        .map(|item| match item {
            CssValue::Function { name, args } => {
                let lower = name.to_ascii_lowercase();
                let canon = canonical_transform_fn(name);
                let rendered: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(idx, arg)| match lower.as_str() {
                        "translate" | "translatex" | "translatey" | "translatez"
                        | "translate3d" => format_lp_text(arg, ctx, false)
                            .unwrap_or_else(|| format_value_with_lengths(arg, ctx)),
                        "perspective" => {
                            if let CssValue::Ident(s) = arg {
                                s.to_ascii_lowercase()
                            } else {
                                format_lp_text(arg, ctx, true)
                                    .unwrap_or_else(|| format_value_with_lengths(arg, ctx))
                            }
                        }
                        "rotate" | "rotatex" | "rotatey" | "rotatez" | "skew" | "skewx"
                        | "skewy" => format_angle_arg(arg, ctx),
                        "rotate3d" if idx == 3 => format_angle_arg(arg, ctx),
                        _ => format_value_with_lengths(arg, ctx),
                    })
                    .collect();
                format!("{canon}({})", rendered.join(", "))
            }
            other => format_value_with_lengths(other, ctx),
        })
        .collect::<Vec<_>>()
        .join(" ")
}
