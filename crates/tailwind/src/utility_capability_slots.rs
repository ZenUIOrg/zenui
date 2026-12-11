//! Tailwind 内部 `--tw-*` 组合槽与任意值显式数据类型提示的能力校验。

use zenui_css::lexer::{CssToken, SpannedToken, has_top_level_semicolon, tokenize};
use zenui_css::value::parse_value;
use zenui_style::cascade::{CapabilityError, CapabilityMatrix, CapabilityStatus};

use crate::candidate::{
    CandidateValue, UtilityCandidate, parse_candidate_value, split_top_level,
    trailing_arbitrary_value_group,
};
use crate::ecma::trim_js;
use crate::order::{AstNode, VariantValue, VariantValueKind};
use crate::value_ast::{FlatValueAst, FlatValueNode, UnmatchedCloseParen};

/// 检测任意声明值在顶层（非括号/方括号/大括号内部）是否携带非法 `;`，
/// 防止尾部 `;` 在 `parse_inline_style` 拆分空切片时被静默吸收。
pub(crate) fn value_has_top_level_semicolon(val: &str) -> bool {
    has_top_level_semicolon(val)
}

/// 校验全部 Tailwind 内部 `--tw-*` 组合槽（穷举覆盖 `TW_PROPERTIES` 全部 127 项），
/// 防止非法任意轴值或延后/不支持特性借自定义属性绕过 S01 门禁。
pub(crate) fn check_tailwind_internal_prop(
    property: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<bool, CapabilityError> {
    match property {
        "--tw-translate-x" | "--tw-translate-y" => {
            check_single_axis_tw_value(property, "translate", val, matrix)?;
            Ok(true)
        }
        // Tailwind 4 数值 `scale-*`（如 `scale-50`）在发出 2D `scale: var(--tw-scale-x) var(--tw-scale-y)` 时
        // 会伴随写入惰性槽位 `--tw-scale-z`，因此此处与 x/y 同步按单轴 `scale` 值校验，拒绝非法任意值同时放行 `scale-*`。
        "--tw-scale-x" | "--tw-scale-y" | "--tw-scale-z" => {
            check_single_axis_tw_value(property, "scale", val, matrix)?;
            Ok(true)
        }
        "--tw-border-style" | "--tw-outline-style" | "--tw-ease" | "--tw-duration"
        | "--tw-font-weight" | "--tw-leading" | "--tw-tracking" => {
            let target = tw_slot_target_property(property).expect("known --tw-* slot");
            check_tw_slot_as_property(property, target, val, matrix)?;
            Ok(true)
        }
        "--tw-space-x-reverse" | "--tw-space-y-reverse" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S02",
                reason: "`space-x-*`/`space-y-*` margin spacing utilities land with margins in step S02",
                suggestion: Some("use `gap` on the parent container in S01"),
            },
        )),
        "--tw-skew-x" | "--tw-skew-y" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "skew transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                suggestion: Some("use 2D `translate-*`, `scale-*`, or `rotate-*` in S01"),
            },
        )),
        "--tw-gradient-from"
        | "--tw-gradient-via"
        | "--tw-gradient-to"
        | "--tw-gradient-stops"
        | "--tw-gradient-via-stops"
        | "--tw-gradient-position"
        | "--tw-gradient-from-position"
        | "--tw-gradient-via-position"
        | "--tw-gradient-to-position" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "gradient stops and paint layers land in step S03",
                suggestion: None,
            },
        )),
        "--tw-shadow"
        | "--tw-shadow-color"
        | "--tw-shadow-alpha"
        | "--tw-inset-shadow"
        | "--tw-inset-shadow-color"
        | "--tw-inset-shadow-alpha"
        | "--tw-text-shadow-color"
        | "--tw-text-shadow-alpha" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "Tailwind multi-layer, colored, inset, and text shadow tokens land in step S03",
                suggestion: Some(
                    "use `[box-shadow:0_2px_4px_#000]` for a single outer shadow in S01",
                ),
            },
        )),
        "--tw-ring-inset"
        | "--tw-ring-offset-width"
        | "--tw-ring-offset-color"
        | "--tw-ring-offset-shadow"
        | "--tw-ring-color"
        | "--tw-ring-shadow"
        | "--tw-inset-ring-color"
        | "--tw-inset-ring-shadow" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "ring box-shadow composition lands in step S03",
                suggestion: Some("use `outline-*` or `border-*` in S01"),
            },
        )),
        "--tw-divide-x-reverse" | "--tw-divide-y-reverse" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "per-side divider borders land in step S03",
                suggestion: None,
            },
        )),
        "--tw-content" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "generated content (`content` / `::before` / `::after`) lands in step S03",
                suggestion: Some("render an explicit child element in S01"),
            },
        )),
        "--tw-ordinal"
        | "--tw-slashed-zero"
        | "--tw-numeric-figure"
        | "--tw-numeric-spacing"
        | "--tw-numeric-fraction" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S03",
                reason: "`font-variant-numeric` typographic features land in step S03",
                suggestion: None,
            },
        )),
        "--tw-blur"
        | "--tw-brightness"
        | "--tw-contrast"
        | "--tw-grayscale"
        | "--tw-hue-rotate"
        | "--tw-invert"
        | "--tw-opacity"
        | "--tw-saturate"
        | "--tw-sepia"
        | "--tw-drop-shadow"
        | "--tw-drop-shadow-alpha"
        | "--tw-drop-shadow-color"
        | "--tw-drop-shadow-size" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S05",
                reason: "filter layers and drop-shadow effects land in step S05",
                suggestion: Some("use `opacity` or `color-mix()` in S01"),
            },
        )),
        "--tw-scroll-snap-strictness" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "scroll-snap behaviors land in step S06",
                suggestion: None,
            },
        )),
        "--tw-scrollbar-thumb" | "--tw-scrollbar-track" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S06",
                reason: "custom scrollbar colors land in step S06",
                suggestion: None,
            },
        )),
        "--tw-contain-size"
        | "--tw-contain-layout"
        | "--tw-contain-paint"
        | "--tw-contain-style" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S07",
                reason: "CSS containment (`contain`) lands in step S07",
                suggestion: None,
            },
        )),
        "--tw-backdrop-blur"
        | "--tw-backdrop-brightness"
        | "--tw-backdrop-contrast"
        | "--tw-backdrop-grayscale"
        | "--tw-backdrop-hue-rotate"
        | "--tw-backdrop-invert"
        | "--tw-backdrop-opacity"
        | "--tw-backdrop-saturate"
        | "--tw-backdrop-sepia" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S09",
                reason: "`backdrop-filter` requires vello backdrop support scheduled for step S09",
                suggestion: Some(
                    "use a translucent `background-color` via `color-mix(in oklab, ...)`",
                ),
            },
        )),
        "--tw-mask-linear"
        | "--tw-mask-radial"
        | "--tw-mask-conic"
        | "--tw-mask-left"
        | "--tw-mask-right"
        | "--tw-mask-bottom"
        | "--tw-mask-top"
        | "--tw-mask-linear-position"
        | "--tw-mask-linear-from-position"
        | "--tw-mask-linear-to-position"
        | "--tw-mask-linear-from-color"
        | "--tw-mask-linear-to-color"
        | "--tw-mask-radial-from-position"
        | "--tw-mask-radial-to-position"
        | "--tw-mask-radial-from-color"
        | "--tw-mask-radial-to-color"
        | "--tw-mask-radial-shape"
        | "--tw-mask-radial-size"
        | "--tw-mask-radial-position"
        | "--tw-mask-conic-position"
        | "--tw-mask-conic-from-position"
        | "--tw-mask-conic-to-position"
        | "--tw-mask-conic-from-color"
        | "--tw-mask-conic-to-color"
        | "--tw-mask-top-from-position"
        | "--tw-mask-top-to-position"
        | "--tw-mask-top-from-color"
        | "--tw-mask-top-to-color"
        | "--tw-mask-right-from-position"
        | "--tw-mask-right-to-position"
        | "--tw-mask-right-from-color"
        | "--tw-mask-right-to-color"
        | "--tw-mask-bottom-from-position"
        | "--tw-mask-bottom-to-position"
        | "--tw-mask-bottom-from-color"
        | "--tw-mask-bottom-to-color"
        | "--tw-mask-left-from-position"
        | "--tw-mask-left-to-position"
        | "--tw-mask-left-from-color"
        | "--tw-mask-left-to-color" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Deferred {
                step: "S09",
                reason: "CSS masking (`mask-*`) lands in step S09",
                suggestion: None,
            },
        )),
        "--tw-border-spacing-x" | "--tw-border-spacing-y" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "table `border-spacing` is outside ZenUI's Flex/Grid layout model",
                suggestion: "use `gap` in Flex or Grid containers",
            },
        )),
        "--tw-translate-z" | "--tw-rotate-x" | "--tw-rotate-y" | "--tw-rotate-z" => {
            Err(CapabilityError::new(
                property.to_owned(),
                CapabilityStatus::Unsupported {
                    reason: "3D transform composition slots are outside ZenUI's 2D paint transform model",
                    suggestion: "use 2D `translate-x-*`/`translate-y-*`, `scale-*`, or `rotate-*` in S01",
                },
            ))
        }
        "--tw-pan-x" | "--tw-pan-y" | "--tw-pinch-zoom" => Err(CapabilityError::new(
            property.to_owned(),
            CapabilityStatus::Unsupported {
                reason: "browser `touch-action` gesture slots are not supported in ZenUI",
                suggestion: "handle pointer and scroll gestures explicitly in ZenUI",
            },
        )),
        _ => Ok(false),
    }
}

fn tw_slot_target_property(property: &str) -> Option<&'static str> {
    match property {
        "--tw-translate-x" | "--tw-translate-y" => Some("translate"),
        "--tw-scale-x" | "--tw-scale-y" | "--tw-scale-z" => Some("scale"),
        "--tw-border-style" => Some("border-style"),
        "--tw-outline-style" => Some("outline-style"),
        "--tw-ease" => Some("transition-timing-function"),
        "--tw-duration" => Some("transition-duration"),
        "--tw-font-weight" => Some("font-weight"),
        "--tw-leading" => Some("line-height"),
        "--tw-tracking" => Some("letter-spacing"),
        _ => None,
    }
}

fn check_tw_slot_as_property(
    tw_prop: &str,
    target_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if value_has_top_level_semicolon(val) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "Tailwind internal slot value cannot contain a top-level `;`",
                suggestion: "provide a single valid CSS value without embedded `;`",
            },
        ));
    }
    matrix
        .check_declaration_css(target_prop, val)
        .map_err(|err| {
            if matches!(err.status, CapabilityStatus::Unsupported { .. }) {
                CapabilityError::new(format!("{tw_prop}: {val}"), err.status)
            } else {
                err
            }
        })
}

fn check_single_axis_tw_value(
    tw_prop: &str,
    target_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let parsed = parse_value(val).map_err(|_| {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "malformed value in 2D transform axis utility",
                suggestion: "use a valid single-axis CSS length/percentage or number/percentage",
            },
        )
    })?;
    if matches!(
        parsed,
        zenui_css::value::CssValue::Empty | zenui_css::value::CssValue::List { .. }
    ) || matches!(
        &parsed,
        zenui_css::value::CssValue::Ident(kw) if kw.eq_ignore_ascii_case("none")
    ) {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "single-axis 2D transform utility accepts one scalar component (not `none`)",
                suggestion: "provide one length/percentage for `translate-*`, one number/percentage for `scale-*`, or use `translate-none`/`scale-none`",
            },
        ));
    }
    matrix.check_declaration_css(target_prop, val)
}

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
        | "text-decoration-thickness" => matches!(data_type, "length" | "percentage"),
        // Tailwind 4.3.5 的 `text-*` 将 `length`/`percentage`/`size`/`absolute-size`/`relative-size` 均路由至 `font-size`；
        // S01 不支持的字面量关键字（如 `text-[absolute-size:large]`）仍由 `check_property_value` 拦截。
        "font-size" => matches!(
            data_type,
            "length" | "percentage" | "size" | "absolute-size" | "relative-size"
        ),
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
        "outline-offset" | "letter-spacing" | "text-underline-offset" => data_type == "length",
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
        | "fill"
        | "stroke"
        | "text-decoration-color" => data_type == "color",
        "background-image" => matches!(data_type, "image" | "url" | "gradient"),
        "box-shadow" | "text-shadow" => data_type == "shadow",
        "object-position" => data_type == "position",
        "background-position" => matches!(data_type, "position" | "percentage"),
        "background-size" => matches!(data_type, "bg-size" | "length" | "size"),
        "font-family" => matches!(data_type, "family-name" | "generic-name"),
        "container-type" | "container-name" => matches!(data_type, "ident" | "custom-ident"),
        "content" => matches!(data_type, "string" | "url" | "image"),
        "animation" => matches!(data_type, "custom-ident" | "ident" | "time"),
        // 闭默认拒绝未登记的数据类型提示（例如非 S01 专用提示或拼写错误），防止经 `var()` 绕过类型校验。
        _ => false,
    }
}

/// 将规范化后的任意变体选择器（如 `&:is(.foo)`、`&:is(&.a)`、`&:hover`、`& > view`、`.a &`）
/// 还原为与 Tailwind 4.3.5 一致的可嵌入 `:has(...)`/`:not(...)`/`:where(...)` 内层选择器文本：
/// - 若整体形如 `&:is(<inner>)`，先剥去外层 `&:is(...)` 再继续对 `<inner>` 执行 `&` 改写；
/// - 仅当 `&` 位于复合选择器最前端且紧接非 `&` 简单选择器（如 `&:hover`、`&.a`、`&view`）时移除；
/// - 其余位置（独立 `&`、`& > view`、以及非法尾随/中置 `view&`/`.a&`/`.a&.b`）统一替换为 `*`，
///   让 CSS Selectors 4 解析器如实拒绝无效的 `view*`/`.a*`/`.a*.b`。
pub(crate) fn unwrap_compound_arbitrary_selector(selector: &str) -> std::borrow::Cow<'_, str> {
    let body = if let Some(rest) = selector.strip_prefix("&:is(")
        && rest.ends_with(')')
        && crate::candidate::is_single_paren_group(&selector[4..])
    {
        &rest[..rest.len() - 1]
    } else {
        selector
    };
    if !body.contains('&') {
        return std::borrow::Cow::Borrowed(body);
    }
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    for (i, ch) in body.char_indices() {
        if ch != '&' {
            out.push(ch);
            continue;
        }
        let prev_is_compound = i > 0
            && !matches!(
                bytes[i - 1],
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b'('
            );
        let next_is_compound = bytes.get(i + 1).is_some_and(|&b| {
            !matches!(
                b,
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b')' | b'&'
            )
        });
        if prev_is_compound || !next_is_compound {
            out.push('*');
        }
    }
    std::borrow::Cow::Owned(out)
}

/// 对应 Tailwind 4.3.5 `Qe(e)`：从 UTF-16 码元偏移 5 起扫描首个 `' '` / `'\t'` / `'('` 拆分
/// `(name, params)` 并对两侧执行 ECMA-262 `trim_js`，同时返回原始 UTF-8 拆分偏移供主题函数展开重建。
pub(crate) fn split_at_rule_qe(selector: &str) -> Option<(&str, &str, usize)> {
    if !selector.starts_with('@') {
        return None;
    }
    let mut utf16_idx = 0usize;
    let mut split_at = selector.len();
    for (byte_idx, ch) in selector.char_indices() {
        if utf16_idx >= 5 && matches!(ch, ' ' | '\t' | '(') {
            split_at = byte_idx;
            break;
        }
        utf16_idx += ch.len_utf16();
    }
    let name = trim_js(&selector[..split_at]);
    let params = trim_js(&selector[split_at..]);
    Some((name, params, split_at))
}

/// 将任意 `[@...]` 变体按 Tailwind 4.3.5 `Qe(selector)` 序列化格式重建为规范前奏文本，
/// 使编译与能力门禁共用同一 ECMA-262 `trim_js` 拆分真源（同时保留 CSS 注释/转义词法识别）。
pub(crate) fn format_arbitrary_at_rule_qe(selector: &str) -> Option<String> {
    let (name, params, _) = split_at_rule_qe(selector)?;
    if params.is_empty() {
        Some(name.to_owned())
    } else {
        Some(format!("{name} {params}"))
    }
}

/// 对应 Tailwind 4.3.5 `not` 复合变体的 at-rule 前奏取反变换：
/// 按 `not_depth` 逐层切换 `@media`/`@supports` 的前导 `not ` 或 `@container` 的 `<name>? not (...)`，
/// 使 `not-[@media(width>=1px)_and_(height>=1px)]`、`not-supports-[(a)_and_(b)]` 与会被展开为非法
/// `@media not only screen` 的 `not-[@media_only_screen]` 均按真实下沉后的 CSS 前奏接受校验与求值。
pub(crate) fn toggle_not_at_rule_prelude(kw: &str, params: &str, not_depth: usize) -> String {
    let mut cur = params.to_owned();
    for _ in 0..not_depth {
        let trimmed = trim_js(&cur);
        if kw == "container" {
            cur = toggle_not_container_params(trimmed);
        } else {
            let parts = crate::candidate::split_top_level(trimmed, ' ');
            if parts.first().copied() == Some("not") {
                cur = parts[1..].join(" ");
            } else {
                cur = format!("not {trimmed}");
            }
        }
    }
    cur
}

fn toggle_not_container_params(trimmed: &str) -> String {
    let mut ast = FlatValueAst::parse(trimmed, UnmatchedCloseParen::DiscardWordAndParen);
    let is_fn = |ast: &FlatValueAst, idx: usize| {
        ast.roots
            .get(idx)
            .is_some_and(|&id| matches!(ast.nodes[id], FlatValueNode::Function { .. }))
    };
    fn word_at(ast: &FlatValueAst, idx: usize) -> Option<&str> {
        let &id = ast.roots.get(idx)?;
        match &ast.nodes[id] {
            FlatValueNode::Word(w) => Some(w.as_str()),
            _ => None,
        }
    }
    if is_fn(&ast, 0) {
        return format!("not {trimmed}");
    }
    if ast.roots.len() >= 3 && word_at(&ast, 0) == Some("not") && is_fn(&ast, 2) {
        ast.roots.drain(0..2);
        let mut out = String::with_capacity(trimmed.len());
        ast.serialize_into(&mut out);
        return out;
    }
    if ast.roots.len() >= 5
        && word_at(&ast, 0).is_some()
        && word_at(&ast, 2) == Some("not")
        && is_fn(&ast, 4)
    {
        ast.roots.drain(2..4);
        let mut out = String::with_capacity(trimmed.len());
        ast.serialize_into(&mut out);
        return out;
    }
    if ast.roots.len() >= 3 && matches!(word_at(&ast, 0), Some(w) if w != "not") && is_fn(&ast, 2) {
        let sep_id = ast.nodes.len();
        ast.nodes.push(FlatValueNode::Separator(" ".to_owned()));
        let not_id = ast.nodes.len();
        ast.nodes.push(FlatValueNode::Word("not".to_owned()));
        ast.roots.splice(1..1, [sep_id, not_id]);
        let mut out = String::with_capacity(trimmed.len() + 4);
        ast.serialize_into(&mut out);
        return out;
    }
    format!("not {trimmed}")
}

/// 校验 `@container` 变体的 `/name` 必须为单个合法且非保留的 CSS 标识符。
pub(crate) fn check_single_container_name(raw: &str, label: &str) -> Result<(), CapabilityError> {
    let tokens = zenui_css::lexer::tokenize(raw).map_err(|_| {
        CapabilityError::new(
            label,
            CapabilityStatus::Unsupported {
                reason: "invalid container query name",
                suggestion: "use a single valid CSS identifier after `/` such as `@md/card`",
            },
        )
    })?;
    let non_ws: Vec<&zenui_css::lexer::CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, zenui_css::lexer::CssToken::Whitespace))
        .collect();
    if let [zenui_css::lexer::CssToken::Ident(name)] = non_ws.as_slice()
        && !matches!(
            name.to_ascii_lowercase().as_str(),
            "and"
                | "or"
                | "not"
                | "none"
                | "default"
                | "initial"
                | "inherit"
                | "unset"
                | "revert"
                | "revert-layer"
        )
    {
        return Ok(());
    }
    Err(CapabilityError::new(
        label,
        CapabilityStatus::Unsupported {
            reason: "invalid container query name",
            suggestion: "use a single valid CSS identifier after `/` such as `@md/card`",
        },
    ))
}

/// 判断任意 `supports-[...]` 条件是否匹配 Tailwind 4.3.5 的 `/^[\w-]*\s*\(/`。
pub(crate) fn starts_with_supports_fn_or_paren(s: &str) -> bool {
    let rest = s.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    crate::ecma::trim_js_start(rest).starts_with('(')
}

/// 对应 Tailwind 4.3.5 `supports` 变体的 `Y(m)`/`B(h)` 运算符规范化：
/// 经 `FlatValueAst` 遍历全部函数节点，跳过 `selector(...)` 子树，把独立函数 `and(` / `or(` /
/// `not(` 改写为 ` and (` / ` or (` / ` not (`；未改写时按上游 `f ? B(h) : m` 原样返回。
pub(crate) fn normalize_supports_condition_operators(raw: &str) -> String {
    let mut ast = FlatValueAst::parse(raw, UnmatchedCloseParen::DiscardWordAndParen);
    let mut changed = false;
    let mut work: Vec<usize> = ast.roots.iter().rev().copied().collect();
    while let Some(id) = work.pop() {
        if let FlatValueNode::Function {
            value, children, ..
        } = &mut ast.nodes[id]
        {
            if value == "selector" {
                continue;
            }
            if matches!(value.as_str(), "and" | "or" | "not") {
                changed = true;
                *value = format!(" {value} ");
            }
            for &cid in children.iter().rev() {
                work.push(cid);
            }
        }
    }
    if !changed {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len() + 8);
    ast.serialize_into(&mut out);
    out
}

/// 对应 Tailwind 4.3.5 `Qi(e)`：为 `data-*`/`aria-*` 属性选择器等号右侧自动补引号（保留 `i`/`s` 大小写标记）。
pub(crate) fn quote_attr_value(raw: &str) -> String {
    if !raw.contains('=') {
        return raw.to_owned();
    }
    let parts = split_top_level(raw, '=');
    let first = parts[0];
    let rest_joined = parts[1..].join("=");
    let rest = trim_js(&rest_joined);
    if rest.starts_with('\'') || rest.starts_with('"') {
        return raw.to_owned();
    }
    let bytes = rest.as_bytes();
    if bytes.len() > 1
        && bytes[bytes.len() - 2] == b' '
        && matches!(bytes[bytes.len() - 1], b'i' | b'I' | b's' | b'S')
    {
        let flag = char::from(bytes[bytes.len() - 1]);
        let val = &rest[..rest.len() - 2];
        return format!("{first}=\"{val}\" {flag}");
    }
    format!("{first}=\"{rest}\"")
}

/// 将 `data-*` / `aria-*` 功能变体按 Tailwind 4.3.5 规则格式化为属性选择器片段
/// （`data-*` 与任意 `aria-[…]` 经 `Qi()` 自动补引号，命名 `aria-*` 展开为 `[aria-<name>="true"]`），
/// 供编译校验与能力门禁共用同一真源。
pub(crate) fn format_data_or_aria_attr_selector(root: &str, val: &VariantValue) -> String {
    if root == "data" {
        format!("[data-{}]", quote_attr_value(&val.value))
    } else if val.kind == VariantValueKind::Arbitrary {
        format!("[aria-{}]", quote_attr_value(&val.value))
    } else {
        format!("[aria-{}=\"true\"]", val.value)
    }
}

/// 在主题函数展开之前，按 Tailwind 4.3.5 `supports` 变体顺序对原始 `VariantValue` 做分隔符检查、
/// `/^[\w-]*\s*\(/` 包装判定与逻辑运算符规范化，返回 `(raw_invalid, formatted_prelude)`。
pub(crate) fn format_raw_supports_for_expansion(val: &VariantValue) -> (bool, String) {
    let raw = val.value.as_str();
    if trim_js(raw).is_empty() {
        return (true, String::new());
    }
    let raw_invalid = match tokenize(raw) {
        Ok(toks) => has_unbalanced_or_top_level_semi(&toks),
        Err(_) => true,
    };
    let formatted = if val.kind == VariantValueKind::Named {
        format!("({raw}: var(--tw))")
    } else if starts_with_supports_fn_or_paren(raw) {
        normalize_supports_condition_operators(raw)
    } else {
        let with_val = if raw.contains(':') {
            raw.to_owned()
        } else {
            format!("{raw}: var(--tw)")
        };
        if with_val.starts_with('(') && with_val.ends_with(')') {
            with_val
        } else {
            format!("({with_val})")
        }
    };
    (raw_invalid, formatted)
}

/// 检查原始 `supports-*` 值词法流是否存在未配对分隔符或顶层 `;`（允许合法自定义属性块如 `--x:{color:red;}`）。
pub(crate) fn has_unbalanced_or_top_level_semi(tokens: &[SpannedToken]) -> bool {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Delim {
        Paren,
        Bracket,
        Brace,
    }
    let mut stack: Vec<Delim> = Vec::new();
    for tok in tokens {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(Delim::Paren),
            CssToken::LeftBracket => stack.push(Delim::Bracket),
            CssToken::LeftBrace => stack.push(Delim::Brace),
            CssToken::RightParen => {
                if stack.pop() != Some(Delim::Paren) {
                    return true;
                }
            }
            CssToken::RightBracket => {
                if stack.pop() != Some(Delim::Bracket) {
                    return true;
                }
            }
            CssToken::RightBrace => {
                if stack.pop() != Some(Delim::Brace) {
                    return true;
                }
            }
            CssToken::Semicolon if stack.is_empty() => return true,
            _ => {}
        }
    }
    !stack.is_empty()
}

#[cfg(test)]
mod tests {
    use super::{
        format_arbitrary_at_rule_qe, format_data_or_aria_attr_selector,
        normalize_supports_condition_operators, quote_attr_value, split_at_rule_qe,
        toggle_not_at_rule_prelude,
    };
    use crate::order::{VariantValue, VariantValueKind};

    #[test]
    fn quotes_data_and_aria_attribute_selectors_matching_tailwind_qi() {
        assert_eq!(quote_attr_value("open"), "open");
        assert_eq!(quote_attr_value("step=1"), r#"step="1""#);
        assert_eq!(
            quote_attr_value("state=hello world"),
            r#"state="hello world""#
        );
        assert_eq!(quote_attr_value("foo=123 i"), r#"foo="123" i"#);
        assert_eq!(quote_attr_value("foo=123 S"), r#"foo="123" S"#);
        assert_eq!(quote_attr_value("foo=bar x"), r#"foo="bar x""#);
        assert_eq!(quote_attr_value("foo=bar=baz"), r#"foo="bar=baz""#);
        assert_eq!(quote_attr_value("foo="), r#"foo="""#);
        assert_eq!(quote_attr_value("foo~=bar baz"), r#"foo~="bar baz""#);
        assert_eq!(quote_attr_value(r#"foo="bar" i"#), r#"foo="bar" i"#);

        assert_eq!(
            format_data_or_aria_attr_selector(
                "aria",
                &VariantValue {
                    value: "checked".to_owned(),
                    kind: VariantValueKind::Named,
                },
            ),
            r#"[aria-checked="true"]"#
        );
        assert_eq!(
            format_data_or_aria_attr_selector(
                "aria",
                &VariantValue {
                    value: "checked".to_owned(),
                    kind: VariantValueKind::Arbitrary,
                },
            ),
            "[aria-checked]"
        );
        assert_eq!(
            format_data_or_aria_attr_selector(
                "aria",
                &VariantValue {
                    value: "valuenow=50".to_owned(),
                    kind: VariantValueKind::Arbitrary,
                },
            ),
            r#"[aria-valuenow="50"]"#
        );
    }

    /// 以下用例直接作用于候选解码后的原始 `supports-[...]` 文本（其中 `\_` 已解码为字面 `_`）。
    #[test]
    fn normalizes_supports_operators_without_breaking_escapes_quotes_or_semicolons() {
        assert_eq!(
            normalize_supports_condition_operators(r"selector(.a\()and(display:flex)"),
            r"selector(.a\() and (display:flex)"
        );
        assert_eq!(
            normalize_supports_condition_operators(r"(--x:foo\ and(1))"),
            r"(--x:foo\ and(1))"
        );
        assert_eq!(
            normalize_supports_condition_operators(r"(--x:foo\(and(1))"),
            r"(--x:foo\(and(1))"
        );
        assert_eq!(
            normalize_supports_condition_operators(r"(--x:foo\ selector(and(1)))"),
            r"(--x:foo\ selector( and (1)))"
        );
        assert_eq!(
            normalize_supports_condition_operators("(--x:foo_selector(and(1)))"),
            "(--x:foo_selector( and (1)))"
        );
        assert_eq!(
            normalize_supports_condition_operators("(--x:a;and(1))"),
            "(--x:a;and(1))"
        );
        assert_eq!(
            normalize_supports_condition_operators(r#"(--x:""and(1))"#),
            r#"(--x:""and(1))"#
        );
        assert_eq!(
            normalize_supports_condition_operators("(--x:/*and(1)*/1)"),
            "(--x:/*and(1)*/1)"
        );
        // 裸 `\r` 不是 `Y()` 分隔符；`/* selector(*/...` 在 `Y()` 中形成被跳过的 `selector` 子树。
        assert_eq!(
            normalize_supports_condition_operators("(display:flex)\rand(color:red)"),
            "(display:flex)\rand(color:red)"
        );
        assert_eq!(
            normalize_supports_condition_operators("(display:flex)\ror(color:red)"),
            "(display:flex)\ror(color:red)"
        );
        assert_eq!(
            normalize_supports_condition_operators("(\rnot(display:flex))"),
            "(\rnot(display:flex))"
        );
        assert_eq!(
            normalize_supports_condition_operators(
                "((display:flex) /* selector(*/and(color:red)/*)*/)"
            ),
            "((display:flex) /* selector(*/and(color:red)/*)*/)"
        );
        assert_eq!(
            normalize_supports_condition_operators("((display:flex) /* and(color:red) */)"),
            "((display:flex) /*  and (color:red) */)"
        );
        assert_eq!(
            normalize_supports_condition_operators("(display:flex)\r\nand(color:red)"),
            "(display:flex)\n and (color:red)"
        );
        assert_eq!(
            normalize_supports_condition_operators("not(not(display:flex))"),
            " not ( not (display:flex))"
        );
    }

    #[test]
    fn splits_and_formats_arbitrary_at_rules_matching_tailwind_qe() {
        assert_eq!(
            format_arbitrary_at_rule_qe("@media\u{00A0}(width>=1px)").as_deref(),
            Some("@media (width>=1px)")
        );
        assert_eq!(
            format_arbitrary_at_rule_qe("@media \u{FEFF}(width>=1px)").as_deref(),
            Some("@media (width>=1px)")
        );
        assert_eq!(
            format_arbitrary_at_rule_qe("@media\u{0085}(width>=1px)").as_deref(),
            Some("@media\u{0085} (width>=1px)")
        );
        assert_eq!(
            format_arbitrary_at_rule_qe("@starting-style\u{00A0}").as_deref(),
            Some("@starting-style")
        );
        assert_eq!(
            format_arbitrary_at_rule_qe("@supports/*x*/(display:flex)").as_deref(),
            Some("@supports/*x*/ (display:flex)")
        );
        // 非 ASCII 字符在 UTF-16 偏移 5 之前时仍按码元数推进，避免 UTF-8 字节误切。
        assert_eq!(
            split_at_rule_qe("@éé(x)"),
            Some(("@éé(x)", "", "@éé(x)".len()))
        );
        assert_eq!(
            split_at_rule_qe("@éééé(x)"),
            Some(("@éééé", "(x)", "@éééé".len()))
        );
    }

    #[test]
    fn toggles_not_at_rule_preludes_with_js_trim_and_value_ast() {
        assert_eq!(
            toggle_not_at_rule_prelude("media", "\u{00A0}not (width>=1px)", 1),
            "(width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("media", "\u{FEFF}not (width>=1px)", 1),
            "(width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("media", "\u{0085}not (width>=1px)", 1),
            "not \u{0085}not (width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("supports", "\u{FEFF}not (display:flex)", 1),
            "(display:flex)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("container", "\u{00A0}not (width>=1px)", 1),
            "(width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("container", "\u{FEFF}not (width>=1px)", 1),
            "(width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("container", "\u{0085}(width>=1px)", 1),
            "not \u{0085}(width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("container", "card\x0C(width>=1px)", 1),
            "not card\x0C(width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("container", "card\t(width>=1px)", 1),
            "card not\t(width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("container", "card not (width>=1px)", 1),
            "card (width>=1px)"
        );
        assert_eq!(
            toggle_not_at_rule_prelude("container", "card (width>=1px)", 1),
            "card not (width>=1px)"
        );
    }
}
