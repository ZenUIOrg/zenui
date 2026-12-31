//! S09 能力矩阵的背景滤镜（`backdrop-filter`）与遮罩（`mask` / `mask-*`）校验。
//!
//! 遵循 ADR-0086 闭默认（fail-closed）与单一事实源原则：
//! - `backdrop-filter` 直接复用 S05 的 10 个标准 CSS 滤镜函数校验器，显式拒绝 SVG `url(...)`；
//! - `mask-image` / `mask-size` / `mask-repeat` 直接复用 S03 的渐变、尺寸与平铺校验器，
//!   在 `CURRENT` 档位显式拒绝 `url(...)` / `image-set()` / `cross-fade()`；
//! - `mask-position` 严格对齐 CSS Masking 1 与 `FULL_CASCADE` 的 1/2/4 记号 `<position>` 规则；
//! - `mask-origin` / `mask-clip` / `mask-composite` / `mask-mode` / `mask` 简写全量校验。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::capability::CapabilityError;
use super::capability_calc::{
    as_ident_lower, is_length_percentage, is_non_negative_length_percentage, space_items,
};
use super::capability_images::is_supported_gradient_image_value;
use super::capability_paint::is_valid_position_with_vars;
use super::capability_s03::{
    check_gradient_image_list, check_layer_repeat_list, check_layer_size_list,
};
use super::capability_s05::check_filter_list_value;
use super::capability_values::unsupported;

fn comma_layers(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    }
}

/// 校验 S09 `backdrop-filter`（与 `filter` 同源，支持 10 个标准滤镜函数，拒绝 `url(...)`）。
pub(super) fn check_s09_backdrop_filter(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_filter_list_value("backdrop-filter", value, raw_value)
}

/// 校验 S09 `mask-image`（`none` 与 6 种标准 CSS 渐变函数，拒绝 `url()` / `image-set()` / `cross-fade()`）。
pub(super) fn check_s09_mask_image(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_gradient_image_list("mask-image", value, raw_value)
}

/// 校验 S09 `mask-size`（与 `background-size` 同源）。
pub(super) fn check_s09_mask_size(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_layer_size_list("mask-size", value, raw_value)
}

/// 校验 S09 `mask-repeat`（与 `background-repeat` 同源）。
pub(super) fn check_s09_mask_repeat(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_layer_repeat_list("mask-repeat", value, raw_value)
}

/// 校验 S09 `mask-position`（每层 1、2 或 4 记号 `<position>`，对齐 `FULL_CASCADE` 严格归一化）。
pub(super) fn check_s09_mask_position(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(unsupported!(
            "mask-position",
            raw_value,
            "empty `mask-position` list",
            "use valid CSS position keywords or lengths/percentages",
        ));
    }
    for layer in layers {
        let Some(items) = space_items(layer) else {
            return Err(unsupported!(
                "mask-position",
                raw_value,
                "invalid `mask-position` layer",
                "use valid CSS position keywords or lengths/percentages",
            ));
        };
        if items.is_empty() || items.len() > 4 {
            return Err(unsupported!(
                "mask-position",
                raw_value,
                "`mask-position` expects 1, 2, or 4 position tokens per layer",
                "use `center`, `top left`, `50% 50%`, or 4-token edge-offset pairs",
            ));
        }
        let refs: Vec<&CssValue> = items.iter().collect();
        if !is_valid_position_with_vars(&refs, false, 4) {
            return Err(unsupported!(
                "mask-position",
                raw_value,
                "invalid `mask-position` syntax",
                "use `center`, `left top`, `50% 50%`, or 4-token edge-offset pairs",
            ));
        }
    }
    Ok(())
}

macro_rules! check_mask_keyword_list {
    ($prop:expr, $val:expr, $raw:expr, $allowed:expr, $reason:expr, $suggestion:expr $(,)?) => {
        check_mask_keyword_list_impl(
            $prop,
            $val,
            $raw,
            $allowed,
            crate::cascade::capability::cap_reason!($reason),
            crate::cascade::capability::cap_hint!($suggestion),
        )
    };
}

fn check_mask_keyword_list_impl(
    prop_name: &'static str,
    value: &CssValue,
    raw_value: &str,
    allowed: &[&str],
    reason: &'static str,
    suggestion: &'static str,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return Err(super::capability_values::unsupported_impl(
            prop_name, raw_value, reason, suggestion,
        ));
    }
    for layer in layers {
        if matches!(layer, CssValue::Var { .. }) {
            continue;
        }
        if as_ident_lower(layer)
            .as_deref()
            .is_some_and(|kw| allowed.contains(&kw))
        {
            continue;
        }
        return Err(super::capability_values::unsupported_impl(
            prop_name, raw_value, reason, suggestion,
        ));
    }
    Ok(())
}

/// 校验 S09 `mask-origin`（`<coord-box>` 逗号列表）。
pub(super) fn check_s09_mask_origin(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_mask_keyword_list!(
        "mask-origin",
        value,
        raw_value,
        &[
            "border-box",
            "padding-box",
            "content-box",
            "fill-box",
            "stroke-box",
            "view-box",
        ],
        "unsupported `mask-origin` value",
        "use `border-box`, `padding-box`, `content-box`, `fill-box`, `stroke-box`, or `view-box`",
    )
}

/// 校验 S09 `mask-clip`（`<coord-box> | no-clip` 逗号列表）。
pub(super) fn check_s09_mask_clip(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_mask_keyword_list!(
        "mask-clip",
        value,
        raw_value,
        &[
            "border-box",
            "padding-box",
            "content-box",
            "no-clip",
            "fill-box",
            "stroke-box",
            "view-box",
        ],
        "unsupported `mask-clip` value",
        "use `border-box`, `padding-box`, `content-box`, `no-clip`, `fill-box`, `stroke-box`, or `view-box`",
    )
}

/// 校验 S09 `mask-composite`（`add | subtract | intersect | exclude` 逗号列表）。
pub(super) fn check_s09_mask_composite(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_mask_keyword_list!(
        "mask-composite",
        value,
        raw_value,
        &["add", "subtract", "intersect", "exclude"],
        "unsupported `mask-composite` value",
        "use `add`, `subtract`, `intersect`, or `exclude`",
    )
}

/// 校验 S09 `mask-mode`（`alpha | luminance | match-source` 逗号列表）。
pub(super) fn check_s09_mask_mode(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    check_mask_keyword_list!(
        "mask-mode",
        value,
        raw_value,
        &["alpha", "luminance", "match-source"],
        "unsupported `mask-mode` value",
        "use `alpha`, `luminance`, or `match-source`",
    )
}

fn is_valid_mask_shorthand_layer(layer: &CssValue) -> bool {
    let Some(items) = space_items(layer) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut images = 0u8;
    let mut repeat_count = 0u8;
    let mut repeat_locked = false;
    let mut repeat_ended = false;
    let mut coord_boxes = 0u8;
    let mut saw_no_clip = false;
    let mut composites = 0u8;
    let mut modes = 0u8;
    let mut pos_tokens: Vec<&CssValue> = Vec::new();
    let mut concrete_pos_count = 0u8;
    let mut pos_ended = false;
    let mut last_was_pos_or_var = false;
    let mut in_size = false;
    let mut saw_slash = false;
    let mut size_count = 0u8;
    let mut size_keyword = false;
    let mut saw_var_in_size = false;

    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            if in_size {
                saw_var_in_size = true;
            } else if !pos_ended {
                pos_tokens.push(item);
                last_was_pos_or_var = true;
            }
            if repeat_count > 0 {
                repeat_ended = true;
            }
            continue;
        }
        if matches!(item, CssValue::Delim('/')) {
            if saw_slash || !last_was_pos_or_var || pos_tokens.is_empty() {
                return false;
            }
            saw_slash = true;
            in_size = true;
            pos_ended = true;
            last_was_pos_or_var = false;
            continue;
        }
        if in_size {
            if let Some(kw) = as_ident_lower(item) {
                match kw.as_str() {
                    "cover" | "contain" if size_count == 0 && !saw_var_in_size => {
                        size_count = 1;
                        size_keyword = true;
                        in_size = false;
                        last_was_pos_or_var = false;
                        continue;
                    }
                    "auto" if !size_keyword && size_count < 2 => {
                        size_count += 1;
                        if size_count == 2 {
                            in_size = false;
                        }
                        last_was_pos_or_var = false;
                        continue;
                    }
                    _ => {}
                }
            }
            if !size_keyword && size_count < 2 && is_non_negative_length_percentage(item) {
                size_count += 1;
                if size_count == 2 {
                    in_size = false;
                }
                last_was_pos_or_var = false;
                continue;
            }
            if size_count == 0 && !saw_var_in_size {
                return false;
            }
            in_size = false;
        }
        if is_supported_gradient_image_value(item)
            || as_ident_lower(item).as_deref() == Some("none")
        {
            images += 1;
            if images > 1 {
                return false;
            }
            last_was_pos_or_var = false;
            if concrete_pos_count > 0 {
                pos_ended = true;
            } else {
                pos_tokens.clear();
            }
            if repeat_count > 0 {
                repeat_ended = true;
            }
            continue;
        }
        if let Some(kw) = as_ident_lower(item) {
            match kw.as_str() {
                "repeat-x" | "repeat-y" => {
                    if repeat_count > 0 {
                        return false;
                    }
                    repeat_count = 2;
                    repeat_locked = true;
                    repeat_ended = true;
                    last_was_pos_or_var = false;
                    if concrete_pos_count > 0 {
                        pos_ended = true;
                    } else {
                        pos_tokens.clear();
                    }
                    continue;
                }
                "repeat" | "space" | "round" | "no-repeat" => {
                    if repeat_locked || repeat_ended || repeat_count >= 2 {
                        return false;
                    }
                    repeat_count += 1;
                    last_was_pos_or_var = false;
                    if concrete_pos_count > 0 {
                        pos_ended = true;
                    } else {
                        pos_tokens.clear();
                    }
                    continue;
                }
                "no-clip" => {
                    if saw_no_clip || coord_boxes >= 2 {
                        return false;
                    }
                    saw_no_clip = true;
                    last_was_pos_or_var = false;
                    if concrete_pos_count > 0 {
                        pos_ended = true;
                    } else {
                        pos_tokens.clear();
                    }
                    if repeat_count > 0 {
                        repeat_ended = true;
                    }
                    continue;
                }
                "border-box" | "padding-box" | "content-box" | "fill-box" | "stroke-box"
                | "view-box" => {
                    if (saw_no_clip && coord_boxes >= 1) || coord_boxes >= 2 {
                        return false;
                    }
                    coord_boxes += 1;
                    last_was_pos_or_var = false;
                    if concrete_pos_count > 0 {
                        pos_ended = true;
                    } else {
                        pos_tokens.clear();
                    }
                    if repeat_count > 0 {
                        repeat_ended = true;
                    }
                    continue;
                }
                "add" | "subtract" | "intersect" | "exclude" => {
                    composites += 1;
                    if composites > 1 {
                        return false;
                    }
                    last_was_pos_or_var = false;
                    if concrete_pos_count > 0 {
                        pos_ended = true;
                    } else {
                        pos_tokens.clear();
                    }
                    if repeat_count > 0 {
                        repeat_ended = true;
                    }
                    continue;
                }
                "alpha" | "luminance" | "match-source" => {
                    modes += 1;
                    if modes > 1 {
                        return false;
                    }
                    last_was_pos_or_var = false;
                    if concrete_pos_count > 0 {
                        pos_ended = true;
                    } else {
                        pos_tokens.clear();
                    }
                    if repeat_count > 0 {
                        repeat_ended = true;
                    }
                    continue;
                }
                "top" | "bottom" | "left" | "right" | "center" => {
                    if pos_ended || concrete_pos_count >= 4 {
                        return false;
                    }
                    concrete_pos_count += 1;
                    pos_tokens.push(item);
                    last_was_pos_or_var = true;
                    if repeat_count > 0 {
                        repeat_ended = true;
                    }
                    continue;
                }
                _ => {}
            }
        }
        if is_length_percentage(item) {
            if pos_ended || concrete_pos_count >= 4 {
                return false;
            }
            concrete_pos_count += 1;
            pos_tokens.push(item);
            last_was_pos_or_var = true;
            if repeat_count > 0 {
                repeat_ended = true;
            }
            continue;
        }
        return false;
    }
    if !is_valid_position_with_vars(&pos_tokens, false, 4) {
        return false;
    }
    !(saw_slash && size_count == 0 && !saw_var_in_size)
}

/// 校验 S09 `mask` 简写（支持多图层与全部 8 个长手分量，拒绝 `url()` / `image-set()` / `cross-fade()`）。
pub(super) fn check_s09_mask_shorthand(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let layers = comma_layers(value);
    if !layers.is_empty() && layers.iter().all(is_valid_mask_shorthand_layer) {
        return Ok(());
    }
    Err(unsupported!(
        "mask",
        raw_value,
        "unsupported `mask` shorthand value (note: `url()`, `image-set()`, and `cross-fade()` are unsupported)",
        "use `none` or CSS gradient(s) with mask position/size/repeat/origin/clip/composite/mode",
    ))
}
