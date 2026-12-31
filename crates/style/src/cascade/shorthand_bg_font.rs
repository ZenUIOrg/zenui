//! `background`、`background-position` 与 `font` 简写展开及二维 `<position>` 轴向归一化。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::calc_eval::EvalQty;
use super::property::StandardProperty;
use super::shorthand::space_items;
use super::shorthand_expand::{
    calc_eval_kind, is_color_val, is_length_or_pct_val, is_length_unit,
    is_non_neg_length_or_pct_val, slice_to_css_value,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PosAxisKind {
    HorizKw,
    VertKw,
    Center,
    LengthPct,
}

fn classify_position_item(v: &CssValue) -> Option<PosAxisKind> {
    if let CssValue::Ident(s) = v {
        match s.to_ascii_lowercase().as_str() {
            "left" | "right" => return Some(PosAxisKind::HorizKw),
            "top" | "bottom" => return Some(PosAxisKind::VertKw),
            "center" => return Some(PosAxisKind::Center),
            _ => return None,
        }
    }
    if is_length_or_pct_val(v) {
        Some(PosAxisKind::LengthPct)
    } else {
        None
    }
}

pub(super) fn is_bg_position_item(v: &CssValue) -> bool {
    classify_position_item(v).is_some()
}

pub(super) fn is_bg_size_item(v: &CssValue) -> bool {
    if is_non_neg_length_or_pct_val(v) {
        return true;
    }
    matches!(
        v,
        CssValue::Ident(s)
            if matches!(s.to_ascii_lowercase().as_str(), "auto" | "cover" | "contain")
    )
}

pub(super) fn is_bg_image_item(v: &CssValue) -> bool {
    match v {
        CssValue::Ident(s) => s.eq_ignore_ascii_case("none"),
        CssValue::Function { name, .. } => matches!(
            name.to_ascii_lowercase().as_str(),
            "url"
                | "image-set"
                | "linear-gradient"
                | "radial-gradient"
                | "conic-gradient"
                | "repeating-linear-gradient"
                | "repeating-radial-gradient"
                | "repeating-conic-gradient"
        ),
        _ => false,
    }
}

fn position_kw_to_pct(v: &CssValue) -> CssValue {
    match v {
        CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
            "left" | "top" => CssValue::Percentage(0.0),
            "center" => CssValue::Percentage(50.0),
            "right" | "bottom" => CssValue::Percentage(100.0),
            _ => v.clone(),
        },
        other => other.clone(),
    }
}

/// 将 1 或 2 记号 `<position>` 按 CSS Backgrounds 3 规则归一化为 `(x, y)` 轴值；
/// 垂直关键字在前配水平关键字或 `center` 时交换轴向（如 `bottom left` -> `0% 100%`），
/// 拒绝同轴冲突（`left right`/`top bottom`）以及垂直关键字后接长度/百分比（`top 10px`）。
pub(crate) fn normalize_position_1_or_2(items: &[CssValue]) -> Option<(CssValue, CssValue)> {
    match items {
        [a] => {
            let kind = classify_position_item(a)?;
            match kind {
                PosAxisKind::VertKw => Some((CssValue::Percentage(50.0), position_kw_to_pct(a))),
                _ => Some((position_kw_to_pct(a), CssValue::Percentage(50.0))),
            }
        }
        [a, b] => {
            let ka = classify_position_item(a)?;
            let kb = classify_position_item(b)?;
            match (ka, kb) {
                (
                    PosAxisKind::HorizKw | PosAxisKind::Center | PosAxisKind::LengthPct,
                    PosAxisKind::VertKw | PosAxisKind::Center | PosAxisKind::LengthPct,
                ) => Some((position_kw_to_pct(a), position_kw_to_pct(b))),
                (PosAxisKind::VertKw, PosAxisKind::HorizKw | PosAxisKind::Center)
                | (PosAxisKind::Center, PosAxisKind::HorizKw) => {
                    Some((position_kw_to_pct(b), position_kw_to_pct(a)))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// 将 1~4 记号 `<bg-position>` 归一化为 `(x, y)` 轴分量（允许 3 记号边偏移，仅限 `background-position` 与 `background` 简写）。
pub(crate) fn normalize_position_1_to_4(items: &[CssValue]) -> Option<(CssValue, CssValue)> {
    normalize_position(items, true)
}

/// 将 1/2/4 记号 `<position>` 归一化为 `(x, y)` 轴分量（拒绝 3 记号形式，用于 `object-position`、`mask-position`、渐变与图形定位）。
pub(crate) fn normalize_position_strict(items: &[CssValue]) -> Option<(CssValue, CssValue)> {
    normalize_position(items, false)
}

fn normalize_position(items: &[CssValue], allow_three_value: bool) -> Option<(CssValue, CssValue)> {
    let make_edge_offset = |edge: &CssValue, off: &CssValue| CssValue::List {
        separator: ListSeparator::Space,
        items: vec![edge.clone(), off.clone()],
    };
    match items {
        [_] | [_, _] => normalize_position_1_or_2(items),
        [a, b, c] if allow_three_value => {
            let (ka, kb, kc) = (
                classify_position_item(a)?,
                classify_position_item(b)?,
                classify_position_item(c)?,
            );
            match (ka, kb, kc) {
                (
                    PosAxisKind::HorizKw,
                    PosAxisKind::LengthPct,
                    PosAxisKind::VertKw | PosAxisKind::Center,
                ) => Some((make_edge_offset(a, b), position_kw_to_pct(c))),
                (
                    PosAxisKind::VertKw,
                    PosAxisKind::LengthPct,
                    PosAxisKind::HorizKw | PosAxisKind::Center,
                ) => Some((position_kw_to_pct(c), make_edge_offset(a, b))),
                (
                    PosAxisKind::HorizKw | PosAxisKind::Center,
                    PosAxisKind::VertKw,
                    PosAxisKind::LengthPct,
                ) => Some((position_kw_to_pct(a), make_edge_offset(b, c))),
                (
                    PosAxisKind::VertKw | PosAxisKind::Center,
                    PosAxisKind::HorizKw,
                    PosAxisKind::LengthPct,
                ) => Some((make_edge_offset(b, c), position_kw_to_pct(a))),
                _ => None,
            }
        }
        [a, b, c, d] => {
            let (ka, kb, kc, kd) = (
                classify_position_item(a)?,
                classify_position_item(b)?,
                classify_position_item(c)?,
                classify_position_item(d)?,
            );
            match (ka, kb, kc, kd) {
                (
                    PosAxisKind::HorizKw,
                    PosAxisKind::LengthPct,
                    PosAxisKind::VertKw,
                    PosAxisKind::LengthPct,
                ) => Some((make_edge_offset(a, b), make_edge_offset(c, d))),
                (
                    PosAxisKind::VertKw,
                    PosAxisKind::LengthPct,
                    PosAxisKind::HorizKw,
                    PosAxisKind::LengthPct,
                ) => Some((make_edge_offset(c, d), make_edge_offset(a, b))),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn expand_background_position(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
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
    let mut xs = Vec::with_capacity(layers.len());
    let mut ys = Vec::with_capacity(layers.len());
    for layer in layers {
        let items = space_items(layer);
        let (x, y) = normalize_position_1_to_4(&items)?;
        xs.push(x);
        ys.push(y);
    }
    Some(vec![
        (P::BackgroundPositionX, wrap_comma_layers(xs)),
        (P::BackgroundPositionY, wrap_comma_layers(ys)),
    ])
}

struct BackgroundLayerValues {
    color: CssValue,
    image: CssValue,
    pos_x: CssValue,
    pos_y: CssValue,
    size: CssValue,
    repeat: CssValue,
    origin: CssValue,
    clip: CssValue,
    attachment: CssValue,
}

pub(super) fn wrap_comma_layers(mut items: Vec<CssValue>) -> CssValue {
    if items.len() == 1 {
        items.pop().unwrap()
    } else {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        }
    }
}

pub(crate) fn expand_background_shorthand(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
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

    let mut images = Vec::with_capacity(layers.len());
    let mut pos_xs = Vec::with_capacity(layers.len());
    let mut pos_ys = Vec::with_capacity(layers.len());
    let mut sizes = Vec::with_capacity(layers.len());
    let mut repeats = Vec::with_capacity(layers.len());
    let mut origins = Vec::with_capacity(layers.len());
    let mut clips = Vec::with_capacity(layers.len());
    let mut attachments = Vec::with_capacity(layers.len());
    let mut final_color = None;

    for (idx, layer) in layers.iter().enumerate() {
        let layer_items = space_items(layer);
        let allow_color = idx + 1 == layers.len();
        let parsed = parse_single_background_layer(&layer_items, allow_color)?;
        images.push(parsed.image);
        pos_xs.push(parsed.pos_x);
        pos_ys.push(parsed.pos_y);
        sizes.push(parsed.size);
        repeats.push(parsed.repeat);
        origins.push(parsed.origin);
        clips.push(parsed.clip);
        attachments.push(parsed.attachment);
        if allow_color {
            final_color = Some(parsed.color);
        }
    }

    // CSS Compositing and Blending 1：reset-only 长手 `background-blend-mode`
    // 在 `background` 简写出现时总是重置为初始值 `normal`，不参与简写语法解析。
    Some(vec![
        (P::BackgroundColor, final_color?),
        (P::BackgroundImage, wrap_comma_layers(images)),
        (P::BackgroundPositionX, wrap_comma_layers(pos_xs)),
        (P::BackgroundPositionY, wrap_comma_layers(pos_ys)),
        (P::BackgroundSize, wrap_comma_layers(sizes)),
        (P::BackgroundRepeat, wrap_comma_layers(repeats)),
        (P::BackgroundOrigin, wrap_comma_layers(origins)),
        (P::BackgroundClip, wrap_comma_layers(clips)),
        (P::BackgroundAttachment, wrap_comma_layers(attachments)),
        (P::BackgroundBlendMode, CssValue::Ident("normal".to_owned())),
    ])
}

pub(super) fn is_single_axis_repeat_kw(v: &CssValue) -> bool {
    matches!(
        v,
        CssValue::Ident(s)
            if matches!(
                s.to_ascii_lowercase().as_str(),
                "repeat" | "no-repeat" | "round" | "space"
            )
    )
}

pub(super) fn is_any_repeat_kw(v: &CssValue) -> bool {
    is_single_axis_repeat_kw(v)
        || matches!(
            v,
            CssValue::Ident(s)
                if s.eq_ignore_ascii_case("repeat-x") || s.eq_ignore_ascii_case("repeat-y")
        )
}

fn parse_single_background_layer(
    items: &[CssValue],
    allow_color: bool,
) -> Option<BackgroundLayerValues> {
    if items.is_empty() {
        return None;
    }
    let mut color = CssValue::Color(zenui_css_value_parse::value::CssColor::Named {
        name: "transparent",
        rgba: [0, 0, 0, 0],
        raw: None,
    });
    let mut image = CssValue::Ident("none".to_owned());
    let mut repeat = CssValue::Ident("repeat".to_owned());
    let mut attachment = CssValue::Ident("scroll".to_owned());
    let mut pos_x = CssValue::Percentage(0.0);
    let mut pos_y = CssValue::Percentage(0.0);
    let mut size = CssValue::Ident("auto".to_owned());
    let mut origin = CssValue::Ident("padding-box".to_owned());
    let mut clip = CssValue::Ident("border-box".to_owned());

    let mut seen_color = false;
    let mut seen_image = false;
    let mut seen_repeat = false;
    let mut seen_attachment = false;
    let mut seen_pos = false;
    let mut box_count = 0u8;
    let mut seen_clip_only = false;

    let mut i = 0;
    while i < items.len() {
        let item = &items[i];
        if is_color_val(item) {
            if !allow_color || seen_color {
                return None;
            }
            seen_color = true;
            color = item.clone();
            i += 1;
        } else if is_bg_image_item(item) {
            if seen_image {
                return None;
            }
            seen_image = true;
            image = item.clone();
            i += 1;
        } else if is_any_repeat_kw(item) {
            if seen_repeat {
                return None;
            }
            seen_repeat = true;
            if is_single_axis_repeat_kw(item)
                && let Some(next) = items.get(i + 1)
                && is_single_axis_repeat_kw(next)
            {
                repeat = CssValue::List {
                    separator: ListSeparator::Space,
                    items: vec![item.clone(), next.clone()],
                };
                i += 2;
            } else {
                repeat = item.clone();
                i += 1;
            }
        } else if let CssValue::Ident(s) = item
            && matches!(
                s.to_ascii_lowercase().as_str(),
                "scroll" | "fixed" | "local"
            )
        {
            if seen_attachment {
                return None;
            }
            seen_attachment = true;
            attachment = item.clone();
            i += 1;
        } else if let CssValue::Ident(s) = item
            && matches!(
                s.to_ascii_lowercase().as_str(),
                "border-box" | "padding-box" | "content-box"
            )
        {
            if seen_clip_only {
                if box_count == 0 {
                    origin = item.clone();
                    box_count = 1;
                } else {
                    return None;
                }
            } else if box_count == 0 {
                origin = item.clone();
                clip = item.clone();
                box_count = 1;
            } else if box_count == 1 {
                clip = item.clone();
                box_count = 2;
            } else {
                return None;
            }
            i += 1;
        } else if let CssValue::Ident(s) = item
            && matches!(s.to_ascii_lowercase().as_str(), "text" | "border-area")
        {
            if seen_clip_only || box_count >= 2 {
                return None;
            }
            let first_lower = s.to_ascii_lowercase();
            seen_clip_only = true;
            let mut has_border_area = first_lower == "border-area";
            // CSS Backgrounds 4 `<bg-clip>` 允许紧邻的 `[ border-area || text ]` 组合。
            if let Some(CssValue::Ident(next_s)) = items.get(i + 1) {
                let next_lower = next_s.to_ascii_lowercase();
                if (first_lower == "text" && next_lower == "border-area")
                    || (first_lower == "border-area" && next_lower == "text")
                {
                    has_border_area = true;
                    clip = CssValue::List {
                        separator: ListSeparator::Space,
                        items: vec![
                            CssValue::Ident("border-area".to_owned()),
                            CssValue::Ident("text".to_owned()),
                        ],
                    };
                    i += 2;
                } else {
                    clip = item.clone();
                    i += 1;
                }
            } else {
                clip = item.clone();
                i += 1;
            }
            if has_border_area && box_count == 0 {
                origin = CssValue::Ident("border-box".to_owned());
            }
        } else if is_bg_position_item(item) {
            if seen_pos {
                return None;
            }
            seen_pos = true;
            let pos_start = i;
            let mut max_pos_end = i + 1;
            while max_pos_end < items.len()
                && max_pos_end - pos_start < 4
                && is_bg_position_item(&items[max_pos_end])
            {
                max_pos_end += 1;
            }
            // 最长合法 `<position>` 前缀匹配（支持 1~4 记号如 `right 10px bottom 20px / cover`）。
            let mut chosen = None;
            for end in (pos_start + 1..=max_pos_end).rev() {
                if let Some((px, py)) = normalize_position_1_to_4(&items[pos_start..end]) {
                    chosen = Some((end, px, py));
                    break;
                }
            }
            let (end, px, py) = chosen?;
            i = end;
            pos_x = px;
            pos_y = py;
            if matches!(items.get(i), Some(CssValue::Delim('/'))) {
                i += 1;
                let size_start = i;
                if i >= items.len() || !is_bg_size_item(&items[i]) {
                    return None;
                }
                let is_cover_contain = matches!(
                    &items[i],
                    CssValue::Ident(s)
                        if s.eq_ignore_ascii_case("cover") || s.eq_ignore_ascii_case("contain")
                );
                i += 1;
                if !is_cover_contain
                    && i < items.len()
                    && is_bg_size_item(&items[i])
                    && !matches!(
                        &items[i],
                        CssValue::Ident(s)
                            if s.eq_ignore_ascii_case("cover") || s.eq_ignore_ascii_case("contain")
                    )
                {
                    i += 1;
                }
                size = slice_to_css_value(&items[size_start..i])?;
            }
        } else {
            return None;
        }
    }

    Some(BackgroundLayerValues {
        color,
        image,
        pos_x,
        pos_y,
        size,
        repeat,
        origin,
        clip,
        attachment,
    })
}

fn is_font_size_token(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => calc_eval_kind(v).is_some_and(|q| q.is_length_percentage()),
        CssValue::Ident(s) => matches!(
            s.to_ascii_lowercase().as_str(),
            "xx-small"
                | "x-small"
                | "small"
                | "medium"
                | "large"
                | "x-large"
                | "xx-large"
                | "xxx-large"
                | "smaller"
                | "larger"
        ),
        _ => false,
    }
}

pub(crate) fn is_forbidden_family_ident(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
    )
}

pub(crate) fn is_generic_family_ident(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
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
            | "emoji"
            | "math"
            | "fangsong"
    )
}

pub(crate) fn is_valid_single_family_entry(v: &CssValue) -> bool {
    match v {
        CssValue::String(_) => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => {
            !items.is_empty()
                && !matches!(
                    items.first().and_then(super::value::extract_ident_text),
                    Some(first) if items.len() > 1 && is_generic_family_ident(&first)
                )
                && items.iter().all(|i| {
                    super::value::extract_ident_text(i)
                        .is_some_and(|s| !is_forbidden_family_ident(&s))
                })
        }
        other => {
            super::value::extract_ident_text(other).is_some_and(|s| !is_forbidden_family_ident(&s))
        }
    }
}

fn is_oblique_angle_token(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit }
            if value.is_finite()
                && matches!(
                    unit,
                    zenui_css_value_parse::value::Unit::Deg
                        | zenui_css_value_parse::value::Unit::Rad
                        | zenui_css_value_parse::value::Unit::Turn
                        | zenui_css_value_parse::value::Unit::Grad
                ) =>
        {
            true
        }
        CssValue::Calc(_) => matches!(calc_eval_kind(v), Some(EvalQty::Deg(_))),
        _ => false,
    }
}

pub(crate) fn expand_font_shorthand(value: &CssValue) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    // 逗号在外层优先级解析：`font: 16px/1.5 "Inter", sans-serif` 的首项携带前置修饰、字号、行高与首字体，
    // 后续逗号项均为回退字体族。
    let (first_items, fallback_families): (std::borrow::Cow<'_, [CssValue]>, &[CssValue]) =
        match value {
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } => {
                if items.is_empty() {
                    return None;
                }
                (space_items(&items[0]), &items[1..])
            }
            CssValue::Empty => return None,
            other => (space_items(other), &[]),
        };
    if first_items.is_empty() {
        return None;
    }

    // CSS Fonts 3 `<system-font>` 简写形式：仅允许单一关键字，不可与字号/字重/回退字体列表混写；
    // 重置全部 `font-*` 与 `line-height` 长手并使用通用 `system-ui` 字体族，保证跨平台确定性且不触发注册字体报错。
    if first_items.len() == 1
        && fallback_families.is_empty()
        && let Some(kw) = super::value::extract_ident_text(&first_items[0])
    {
        let sys_size_px = match kw.to_ascii_lowercase().as_str() {
            "caption" | "icon" | "message-box" => Some(16.0),
            "menu" | "small-caption" | "status-bar" => Some(12.0),
            _ => None,
        };
        if let Some(px) = sys_size_px {
            return Some(vec![
                (P::FontStyle, CssValue::Ident("normal".to_owned())),
                (P::FontVariantCaps, CssValue::Ident("normal".to_owned())),
                (P::FontVariantNumeric, CssValue::Ident("normal".to_owned())),
                (P::FontWeight, CssValue::Number(400.0)),
                (P::FontStretch, CssValue::Percentage(100.0)),
                (
                    P::FontSize,
                    CssValue::Dimension {
                        value: px,
                        unit: zenui_css_value_parse::value::Unit::Px,
                    },
                ),
                (P::LineHeight, CssValue::Ident("normal".to_owned())),
                (P::FontFamily, CssValue::Ident("system-ui".to_owned())),
                (P::FontFeatureSettings, CssValue::Ident("normal".to_owned())),
                (
                    P::FontVariationSettings,
                    CssValue::Ident("normal".to_owned()),
                ),
            ]);
        }
    }

    let size_idx = first_items.iter().position(is_font_size_token)?;
    let mut style = CssValue::Ident("normal".to_owned());
    let mut variant_caps = CssValue::Ident("normal".to_owned());
    let mut weight = CssValue::Number(400.0);
    let mut stretch = CssValue::Percentage(100.0);
    let mut seen_style = false;
    let mut seen_weight = false;
    let mut seen_stretch = false;
    let mut seen_variant = false;
    let mut normal_count = 0usize;

    let prefix = &first_items[..size_idx];
    let mut idx = 0usize;
    while idx < prefix.len() {
        let item = &prefix[idx];
        match item {
            CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
                "normal" => {
                    normal_count += 1;
                }
                "italic" => {
                    if seen_style {
                        return None;
                    }
                    seen_style = true;
                    style = item.clone();
                }
                "oblique" => {
                    if seen_style {
                        return None;
                    }
                    seen_style = true;
                    if let Some(next) = prefix.get(idx + 1)
                        && is_oblique_angle_token(next)
                    {
                        style = CssValue::List {
                            separator: ListSeparator::Space,
                            items: vec![item.clone(), next.clone()],
                        };
                        idx += 1;
                    } else {
                        style = item.clone();
                    }
                }
                "bold" | "bolder" | "lighter" => {
                    if seen_weight {
                        return None;
                    }
                    seen_weight = true;
                    weight = item.clone();
                }
                "small-caps" => {
                    if seen_variant {
                        return None;
                    }
                    seen_variant = true;
                    variant_caps = CssValue::Ident("small-caps".to_owned());
                }
                "ultra-condensed" | "extra-condensed" | "condensed" | "semi-condensed"
                | "semi-expanded" | "expanded" | "extra-expanded" | "ultra-expanded" => {
                    if seen_stretch {
                        return None;
                    }
                    seen_stretch = true;
                    stretch = item.clone();
                }
                _ => return None,
            },
            CssValue::Number(n) if n.is_finite() && (1.0..=1000.0).contains(n) => {
                if seen_weight {
                    return None;
                }
                seen_weight = true;
                weight = item.clone();
            }
            CssValue::Calc(_) if matches!(calc_eval_kind(item), Some(EvalQty::Number(_))) => {
                if seen_weight {
                    return None;
                }
                seen_weight = true;
                weight = item.clone();
            }
            _ => return None,
        }
        idx += 1;
    }
    let used_slots = usize::from(seen_style)
        + usize::from(seen_weight)
        + usize::from(seen_stretch)
        + usize::from(seen_variant);
    if normal_count + used_slots > 4 {
        return None;
    }

    let size = first_items[size_idx].clone();
    let (lh, family_start) = if matches!(first_items.get(size_idx + 1), Some(CssValue::Delim('/')))
    {
        (first_items.get(size_idx + 2)?.clone(), size_idx + 3)
    } else {
        (CssValue::Ident("normal".to_owned()), size_idx + 1)
    };
    let first_family_slice = &first_items[family_start..];
    let first_family = slice_to_css_value(first_family_slice)?;
    if !is_valid_single_family_entry(&first_family)
        || !fallback_families.iter().all(is_valid_single_family_entry)
    {
        return None;
    }

    let family = if fallback_families.is_empty() {
        first_family
    } else {
        let mut all = Vec::with_capacity(1 + fallback_families.len());
        all.push(first_family);
        all.extend(fallback_families.iter().cloned());
        CssValue::List {
            separator: ListSeparator::Comma,
            items: all,
        }
    };

    Some(vec![
        (P::FontStyle, style),
        (P::FontVariantCaps, variant_caps),
        (P::FontVariantNumeric, CssValue::Ident("normal".to_owned())),
        (P::FontWeight, weight),
        (P::FontStretch, stretch),
        (P::FontSize, size),
        (P::LineHeight, lh),
        (P::FontFamily, family),
        (P::FontFeatureSettings, CssValue::Ident("normal".to_owned())),
        (
            P::FontVariationSettings,
            CssValue::Ident("normal".to_owned()),
        ),
    ])
}
