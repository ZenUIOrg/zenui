//! Tailwind 任意值显式数据类型提示（`[type:val]` 与 `(type:--var)` 简写）校验。

use zenui_style::cascade::{CapabilityError, CapabilityStatus};

use crate::candidate::{
    CandidateValue, UtilityCandidate, parse_candidate_value, trailing_arbitrary_value_group,
};
use crate::order::AstNode;
use crate::utility_capability_slots::tw_slot_target_property;

/// 校验任意值（含 `[type:val]` 与 `(type:--var)` 简写）的显式数据类型提示是否与实际承载该值的目标属性匹配。
pub(crate) fn check_utility_data_type_hints(
    utility: &UtilityCandidate,
    nodes: &[AstNode],
) -> Result<(), CapabilityError> {
    let UtilityCandidate::Utility { stem, .. } = utility else {
        return Ok(());
    };
    let Some(arb_slice) = trailing_arbitrary_value_group(stem) else {
        return Ok(());
    };
    let Some(CandidateValue::Arbitrary {
        value,
        data_type: Some(dt),
    }) = parse_candidate_value(arb_slice)
    else {
        return Ok(());
    };
    if stem.starts_with("bg-linear-") && dt == "angle" {
        return Ok(());
    }
    // Tailwind 4 的 `drop-shadow-[shadow:...]` 将值改写进 `drop-shadow(... var(--tw-drop-shadow-color, ...))` 后写入 `filter`，
    // 不直接出现在 `box-shadow` 声明中，此处显式对 `drop-shadow-*` 放行 `shadow:` 提示。
    if stem.starts_with("drop-shadow-") && dt == "shadow" {
        return Ok(());
    }
    let mut target_props = Vec::new();
    // 对带固定伴随默认声明的多声明工具（如 `transition-*`），只校验真实承载用户值的目标属性，
    // 避免参数名恰好命中伴随默认声明 `var(--tw-duration, var(--default-transition-duration))` 而绕过门禁。
    if stem.starts_with("transition-") {
        target_props.push("transition-property");
    } else {
        collect_value_carrier_props(nodes, &value, &mut target_props);
        if target_props.is_empty() {
            collect_standard_props(nodes, &mut target_props);
        }
    }
    if target_props.is_empty() {
        return Ok(());
    }
    if target_props
        .iter()
        .any(|prop| data_type_matches_property(&dt, prop))
    {
        return Ok(());
    }
    Err(CapabilityError::new(
        format!("{stem} (`{dt}:` hint)"),
        CapabilityStatus::Unsupported {
            reason: "arbitrary value data-type hint does not match the target CSS property",
            suggestion: "use a data-type hint compatible with the target property (e.g. `length:`, `percentage:`, `number:`, `angle:`, `time:`, `color:`) or omit the hint",
        },
    ))
}

fn value_carries_arbitrary(decl_val: &str, needle: &str) -> bool {
    if decl_val == needle {
        return true;
    }
    if decl_val.starts_with("var(--tw-") {
        return false;
    }
    if decl_val
        .strip_prefix("calc(")
        .and_then(|s| s.strip_suffix(" * -1)"))
        == Some(needle)
    {
        return true;
    }
    if let Some(rest) = decl_val.strip_prefix("color-mix(in oklab, ")
        && rest.starts_with(needle)
        && rest.as_bytes().get(needle.len()) == Some(&b' ')
    {
        return true;
    }
    decl_val.contains(needle)
}

fn collect_value_carrier_props<'a>(nodes: &'a [AstNode], needle: &str, out: &mut Vec<&'a str>) {
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(v),
                ..
            } if value_carries_arbitrary(v, needle) => {
                if !property.starts_with("--") {
                    out.push(property.as_str());
                } else if let Some(target) = tw_slot_target_property(property) {
                    out.push(target);
                }
            }
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => collect_value_carrier_props(nodes, needle, out),
            AstNode::Declaration { .. } => {}
        }
    }
}

fn collect_standard_props<'a>(nodes: &'a [AstNode], out: &mut Vec<&'a str>) {
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(_),
                ..
            } if !property.starts_with("--") => out.push(property.as_str()),
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => collect_standard_props(nodes, out),
            AstNode::Declaration { .. } => {}
        }
    }
}

fn data_type_matches_property(data_type: &str, property: &str) -> bool {
    let prop = property.to_ascii_lowercase();
    match prop.as_str() {
        "padding"
        | "padding-inline"
        | "padding-block"
        | "padding-inline-start"
        | "padding-inline-end"
        | "padding-block-start"
        | "padding-block-end"
        | "padding-top"
        | "padding-right"
        | "padding-bottom"
        | "padding-left"
        | "scroll-padding"
        | "scroll-padding-inline"
        | "scroll-padding-block"
        | "scroll-padding-inline-start"
        | "scroll-padding-inline-end"
        | "scroll-padding-block-start"
        | "scroll-padding-block-end"
        | "scroll-padding-top"
        | "scroll-padding-right"
        | "scroll-padding-bottom"
        | "scroll-padding-left"
        | "margin"
        | "margin-inline"
        | "margin-block"
        | "margin-inline-start"
        | "margin-inline-end"
        | "margin-block-start"
        | "margin-block-end"
        | "margin-top"
        | "margin-right"
        | "margin-bottom"
        | "margin-left"
        | "gap"
        | "column-gap"
        | "row-gap"
        | "width"
        | "min-width"
        | "max-width"
        | "height"
        | "min-height"
        | "max-height"
        | "inset"
        | "inset-inline"
        | "inset-block"
        | "inset-inline-start"
        | "inset-inline-end"
        | "inset-block-start"
        | "inset-block-end"
        | "top"
        | "right"
        | "bottom"
        | "left"
        | "border-radius"
        | "border-top-left-radius"
        | "border-top-right-radius"
        | "border-bottom-right-radius"
        | "border-bottom-left-radius"
        | "border-start-start-radius"
        | "border-start-end-radius"
        | "border-end-start-radius"
        | "border-end-end-radius"
        | "translate"
        | "flex-basis"
        | "text-indent"
        | "word-spacing"
        | "text-decoration-thickness" => matches!(data_type, "length" | "percentage"),
        // CSS Scroll Snap 1 仅允许 `<length>`（不含百分比）用于 `scroll-margin*`。
        "scroll-margin"
        | "scroll-margin-inline"
        | "scroll-margin-block"
        | "scroll-margin-inline-start"
        | "scroll-margin-inline-end"
        | "scroll-margin-block-start"
        | "scroll-margin-block-end"
        | "scroll-margin-top"
        | "scroll-margin-right"
        | "scroll-margin-bottom"
        | "scroll-margin-left" => data_type == "length",
        // Tailwind 4.3.5 的 `text-*` 将 `length`/`percentage`/`size`/`absolute-size`/`relative-size` 均路由至 `font-size`；
        // S08 已放行标准 `font-size` 绝对/相对关键字，非合法字面量仍由 `check_property_value` 拦截。
        "font-size" => matches!(
            data_type,
            "length" | "percentage" | "size" | "absolute-size" | "relative-size"
        ),
        "tab-size" => matches!(data_type, "number" | "integer" | "length"),
        "border-width"
        | "border-inline-width"
        | "border-block-width"
        | "border-inline-start-width"
        | "border-inline-end-width"
        | "border-block-start-width"
        | "border-block-end-width"
        | "border-top-width"
        | "border-right-width"
        | "border-bottom-width"
        | "border-left-width" => matches!(data_type, "length" | "line-width"),
        // Tailwind 4.3.5 的 `outline-*` 将 `length`/`number`/`percentage` 均路由至 `outline-width`；
        // 非法字面量（如 `outline-[number:2]`、`outline-[percentage:50%]`）仍由 `check_s01_border_width_list` 拦截。
        "outline-width" => matches!(data_type, "length" | "number" | "percentage"),
        "outline-offset" | "letter-spacing" | "text-underline-offset" | "filter-blur" => {
            data_type == "length"
        }
        "line-height" | "stroke-width" => {
            matches!(data_type, "length" | "percentage" | "number")
        }
        "flex" => data_type == "number",
        "transition-duration" | "transition-delay" => data_type == "time",
        "transition-timing-function" => {
            matches!(data_type, "easing-function" | "timing-function")
        }
        "transition-property" => matches!(data_type, "custom-ident" | "ident"),
        "rotate" => data_type == "angle",
        "opacity" | "scale" => matches!(data_type, "number" | "percentage"),
        "z-index" | "order" | "grid-column-start" | "grid-column-end" | "grid-row-start"
        | "grid-row-end" | "grid-column" | "grid-row" => data_type == "integer",
        "flex-grow" | "flex-shrink" | "font-weight" => matches!(data_type, "number" | "integer"),
        "aspect-ratio" => matches!(data_type, "ratio" | "number"),
        "grid-template-columns" | "grid-template-rows" | "grid-auto-columns" | "grid-auto-rows" => {
            matches!(data_type, "length" | "percentage" | "flex" | "track-list")
        }
        "color"
        | "background-color"
        | "border-color"
        | "border-top-color"
        | "border-right-color"
        | "border-bottom-color"
        | "border-left-color"
        | "border-inline-color"
        | "border-block-color"
        | "border-inline-start-color"
        | "border-inline-end-color"
        | "border-block-start-color"
        | "border-block-end-color"
        | "outline-color"
        | "caret-color"
        | "accent-color"
        | "scrollbar-color"
        | "fill"
        | "stroke"
        | "text-decoration-color" => data_type == "color",
        "font-stretch" => data_type == "percentage",
        "transform-origin" | "background-position-x" | "background-position-y" => {
            matches!(data_type, "position" | "length" | "percentage")
        }
        "background-image" | "mask-image" => matches!(data_type, "image" | "url" | "gradient"),
        "box-shadow" | "text-shadow" => data_type == "shadow",
        "object-position" => data_type == "position",
        "background-position" | "mask-position" => {
            matches!(data_type, "position" | "percentage" | "length")
        }
        "background-size" | "mask-size" => {
            matches!(data_type, "bg-size" | "length" | "percentage" | "size")
        }
        "mask-conic-stop" => matches!(data_type, "angle" | "percentage" | "length"),
        "font-family" => matches!(data_type, "family-name" | "generic-name"),
        "container-type" | "container-name" | "will-change" | "contain" => {
            matches!(data_type, "ident" | "custom-ident")
        }
        "content" => matches!(data_type, "string" | "url" | "image"),
        "text-overflow" | "font-feature-settings" | "font-variation-settings" => {
            data_type == "string"
        }
        "animation" => matches!(data_type, "custom-ident" | "ident" | "time"),
        // 闭默认拒绝未登记的数据类型提示（例如非 S01 专用提示或拼写错误），防止经 `var()` 绕过类型校验。
        _ => false,
    }
}
