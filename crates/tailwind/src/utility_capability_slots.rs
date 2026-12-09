//! Tailwind 内部 `--tw-*` 组合槽与任意值显式数据类型提示的能力校验。

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::parser::{ParsedDeclaration, parse_inline_style};
use zenui_css::value::parse_value;
use zenui_style::cascade::{CapabilityError, CapabilityMatrix, CapabilityStatus};

use crate::candidate::{CandidateValue, UtilityCandidate, parse_candidate_value};
use crate::order::AstNode;

/// 检测任意声明值在顶层（非括号/方括号/大括号内部）是否携带非法 `;`，
/// 防止尾部 `;` 在 `parse_inline_style` 拆分空切片时被静默吸收。
pub(crate) fn value_has_top_level_semicolon(val: &str) -> bool {
    let Ok(tokens) = tokenize(val) else {
        return true;
    };
    let mut depth = 0usize;
    for tok in &tokens {
        match tok.token {
            CssToken::LeftParen
            | CssToken::Function(_)
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Semicolon if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// 校验全部 Tailwind 内部 `--tw-*` 组合槽（穷举覆盖 `TW_PROPERTIES` 全部 79 项），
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
    let text = format!("{target_prop}: {val}");
    let parsed = parse_inline_style(&text).map_err(|_| {
        CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "malformed CSS value in Tailwind internal slot",
                suggestion: "provide a single valid CSS value for this property",
            },
        )
    })?;
    if parsed.len() != 1
        || !parsed[0].property.eq_ignore_ascii_case(target_prop)
        || parsed[0].important
        || matches!(parsed[0].value, zenui_css::value::CssValue::Empty)
    {
        return Err(CapabilityError::new(
            format!("{tw_prop}: {val}"),
            CapabilityStatus::Unsupported {
                reason: "Tailwind internal slot must contain exactly one valid CSS value",
                suggestion: "provide a single valid CSS value without embedded `;` or `!important`",
            },
        ));
    }
    matrix.check_declaration(&parsed[0])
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
    let probe = ParsedDeclaration {
        property: target_prop.to_owned(),
        value: parsed,
        raw_value: val.to_owned(),
        important: false,
    };
    matrix.check_declaration(&probe)
}

fn extract_trailing_arbitrary(stem: &str) -> Option<&str> {
    let (open, close) = if stem.ends_with(']') {
        (b'[', b']')
    } else if stem.ends_with(')') {
        (b'(', b')')
    } else {
        return None;
    };
    // 与 `candidate::is_single_bracket_group` 对齐的前向扫描：跟踪引号与反斜杠转义，
    // 防止引号内或转义后的 `]`/`[` 破坏深度配对而绕过数据类型门禁。
    let bytes = stem.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut group_start: Option<usize> = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            continue;
        }
        if b == b'\'' || b == b'"' {
            in_quote = Some(b);
            continue;
        }
        if b == open {
            if depth == 0 {
                group_start = Some(idx);
            }
            depth += 1;
        } else if b == close {
            if depth == 0 {
                return None;
            }
            depth -= 1;
            if depth == 0 && idx + 1 == bytes.len() {
                let start = group_start?;
                return (start > 0 && bytes[start - 1] == b'-').then_some(&stem[start..]);
            }
        }
    }
    None
}

/// 校验任意值（含 `[type:val]` 与 `(type:--var)` 简写）的显式数据类型提示是否与实际承载该值的目标属性匹配。
pub(crate) fn check_utility_data_type_hints(
    utility: &UtilityCandidate,
    nodes: &[AstNode],
) -> Result<(), CapabilityError> {
    let UtilityCandidate::Utility { stem, .. } = utility else {
        return Ok(());
    };
    let Some(arb_slice) = extract_trailing_arbitrary(stem) else {
        return Ok(());
    };
    let Some(CandidateValue::Arbitrary {
        value,
        data_type: Some(dt),
    }) = parse_candidate_value(arb_slice)
    else {
        return Ok(());
    };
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
    let dt = data_type.to_ascii_lowercase();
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
        | "text-decoration-thickness" => matches!(dt.as_str(), "length" | "percentage"),
        // Tailwind 4.3.5 的 `text-*` 将 `length`/`percentage`/`size`/`absolute-size`/`relative-size` 均路由至 `font-size`；
        // S01 不支持的字面量关键字（如 `text-[absolute-size:large]`）仍由 `check_property_value` 拦截。
        "font-size" => matches!(
            dt.as_str(),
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
        | "border-left-width" => matches!(dt.as_str(), "length" | "line-width"),
        // Tailwind 4.3.5 的 `outline-*` 将 `length`/`number`/`percentage` 均路由至 `outline-width`；
        // 非法字面量（如 `outline-[number:2]`、`outline-[percentage:50%]`）仍由 `check_s01_border_width_list` 拦截。
        "outline-width" => matches!(dt.as_str(), "length" | "number" | "percentage"),
        "outline-offset" | "letter-spacing" | "text-underline-offset" => dt == "length",
        "line-height" | "stroke-width" => {
            matches!(dt.as_str(), "length" | "percentage" | "number")
        }
        "flex" => dt == "number",
        "transition-duration" | "transition-delay" => dt == "time",
        "transition-timing-function" => {
            matches!(dt.as_str(), "easing-function" | "timing-function")
        }
        "transition-property" => matches!(dt.as_str(), "custom-ident" | "ident"),
        "rotate" => dt == "angle",
        "opacity" | "scale" => matches!(dt.as_str(), "number" | "percentage"),
        "z-index" | "order" | "grid-column-start" | "grid-column-end" | "grid-row-start"
        | "grid-row-end" | "grid-column" | "grid-row" => dt == "integer",
        "flex-grow" | "flex-shrink" | "font-weight" => matches!(dt.as_str(), "number" | "integer"),
        "aspect-ratio" => matches!(dt.as_str(), "ratio" | "number"),
        "grid-template-columns" | "grid-template-rows" | "grid-auto-columns" | "grid-auto-rows" => {
            matches!(dt.as_str(), "length" | "percentage" | "flex" | "track-list")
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
        | "text-decoration-color" => dt == "color",
        "background-image" => matches!(dt.as_str(), "image" | "url" | "gradient"),
        "box-shadow" | "text-shadow" => dt == "shadow",
        "object-position" => dt == "position",
        "background-position" => matches!(
            dt.as_str(),
            "position" | "bg-position" | "length" | "percentage"
        ),
        "background-size" => matches!(dt.as_str(), "bg-size" | "length" | "percentage"),
        "font-family" => matches!(dt.as_str(), "family-name" | "generic-name"),
        "container-type" | "container-name" => matches!(dt.as_str(), "ident" | "custom-ident"),
        "content" => matches!(dt.as_str(), "string" | "url" | "image"),
        "animation" => matches!(dt.as_str(), "custom-ident" | "ident" | "time"),
        // 闭默认拒绝未登记的数据类型提示（例如非 S01 专用提示或拼写错误），防止经 `var()` 绕过类型校验。
        _ => false,
    }
}
