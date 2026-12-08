//! 边框、圆角、环、颜色、排版、阴影、滤镜、变换与动画类 Tailwind 工具展开。

use crate::candidate::{CandidateModifier, CandidateValue, parse_candidate_value};
use crate::order::AstNode;

use super::static_utils::{BOX_SHADOW_VALUE, FILTER_VALUE, TRANSFORM_VALUE};
use super::{ThemeLookup, fraction_to_percent, negate_css, resolve_spacing_arg};

fn resolve_radius_arg(theme: &ThemeLookup, arg: &str) -> Option<String> {
    match arg {
        "none" => Some("0".to_owned()),
        "full" => Some("calc(infinity * 1px)".to_owned()),
        _ => match parse_candidate_value(arg)? {
            CandidateValue::Named(n) if theme.has_prefix("--radius", &n) => {
                Some(format!("var(--radius-{n})"))
            }
            CandidateValue::Arbitrary { value, .. } => Some(value),
            CandidateValue::Named(_) => None,
        },
    }
}

pub(super) fn compile_borders_and_rings(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<Vec<AstNode>> {
    // Border radius
    if !negative && modifier.is_none() {
        if full == "rounded" {
            return Some(vec![AstNode::decl("border-radius", "0.25rem")]);
        }
        const RADIUS_SIDES: &[(&str, &[&str])] = &[
            ("rounded-ss-", &["border-start-start-radius"]),
            ("rounded-se-", &["border-start-end-radius"]),
            ("rounded-ee-", &["border-end-end-radius"]),
            ("rounded-es-", &["border-end-start-radius"]),
            ("rounded-tl-", &["border-top-left-radius"]),
            ("rounded-tr-", &["border-top-right-radius"]),
            ("rounded-br-", &["border-bottom-right-radius"]),
            ("rounded-bl-", &["border-bottom-left-radius"]),
            (
                "rounded-s-",
                &["border-start-start-radius", "border-end-start-radius"],
            ),
            (
                "rounded-e-",
                &["border-start-end-radius", "border-end-end-radius"],
            ),
            (
                "rounded-t-",
                &["border-top-left-radius", "border-top-right-radius"],
            ),
            (
                "rounded-r-",
                &["border-top-right-radius", "border-bottom-right-radius"],
            ),
            (
                "rounded-b-",
                &["border-bottom-right-radius", "border-bottom-left-radius"],
            ),
            (
                "rounded-l-",
                &["border-top-left-radius", "border-bottom-left-radius"],
            ),
            ("rounded-", &["border-radius"]),
        ];
        for &(prefix, props) in RADIUS_SIDES {
            if let Some(arg) = full.strip_prefix(prefix) {
                let val = resolve_radius_arg(theme, arg)?;
                return Some(
                    props
                        .iter()
                        .map(|&p| AstNode::decl(p, val.clone()))
                        .collect(),
                );
            }
        }
    }

    // Border width & color
    if !negative {
        if full == "border" {
            return Some(vec![
                AstNode::decl("border-style", "var(--tw-border-style)"),
                AstNode::decl("border-width", "1px"),
            ]);
        }
        const BORDER_SIDES: &[(&str, &str, &str, &str)] = &[
            (
                "border-x-",
                "border-inline-style",
                "border-inline-width",
                "border-inline-color",
            ),
            (
                "border-y-",
                "border-block-style",
                "border-block-width",
                "border-block-color",
            ),
            (
                "border-s-",
                "border-inline-start-style",
                "border-inline-start-width",
                "border-inline-start-color",
            ),
            (
                "border-e-",
                "border-inline-end-style",
                "border-inline-end-width",
                "border-inline-end-color",
            ),
            (
                "border-t-",
                "border-top-style",
                "border-top-width",
                "border-top-color",
            ),
            (
                "border-r-",
                "border-right-style",
                "border-right-width",
                "border-right-color",
            ),
            (
                "border-b-",
                "border-bottom-style",
                "border-bottom-width",
                "border-bottom-color",
            ),
            (
                "border-l-",
                "border-left-style",
                "border-left-width",
                "border-left-color",
            ),
            ("border-", "border-style", "border-width", "border-color"),
        ];
        for &(prefix, style_p, width_p, color_p) in BORDER_SIDES {
            if let Some(arg) = stem.strip_prefix(prefix) {
                if modifier.is_none() && arg.bytes().all(|b| b.is_ascii_digit()) {
                    return Some(vec![
                        AstNode::decl(style_p, "var(--tw-border-style)"),
                        AstNode::decl(width_p, format!("{arg}px")),
                    ]);
                }
                if let Some(color) = theme.resolve_color_value(arg, modifier) {
                    return Some(vec![AstNode::decl(color_p, color)]);
                }
            }
        }
    }

    // Divide width & color
    if !negative {
        if let Some(arg) = stem.strip_prefix("divide-x-")
            && modifier.is_none()
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::rule(
                    ":where(& > :not(:last-child))",
                    vec![
                        AstNode::decl("--tw-sort", "divide-x-width"),
                        AstNode::decl("--tw-divide-x-reverse", "0"),
                        AstNode::decl("border-inline-style", "var(--tw-border-style)"),
                        AstNode::decl(
                            "border-inline-start-width",
                            format!("calc({arg}px * var(--tw-divide-x-reverse))"),
                        ),
                        AstNode::decl(
                            "border-inline-end-width",
                            format!("calc({arg}px * calc(1 - var(--tw-divide-x-reverse)))"),
                        ),
                    ],
                ),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("divide-y-")
            && modifier.is_none()
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::rule(
                    ":where(& > :not(:last-child))",
                    vec![
                        AstNode::decl("--tw-sort", "divide-y-width"),
                        AstNode::decl("--tw-divide-y-reverse", "0"),
                        AstNode::decl("border-block-style", "var(--tw-border-style)"),
                        AstNode::decl(
                            "border-block-start-width",
                            format!("calc({arg}px * var(--tw-divide-y-reverse))"),
                        ),
                        AstNode::decl(
                            "border-block-end-width",
                            format!("calc({arg}px * calc(1 - var(--tw-divide-y-reverse)))"),
                        ),
                    ],
                ),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("divide-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "divide-color"),
                    AstNode::decl("border-color", color),
                ],
            )]);
        }
    }

    // Outline width / offset / color
    if let Some(arg) = stem.strip_prefix("outline-offset-")
        && modifier.is_none()
        && arg.bytes().all(|b| b.is_ascii_digit())
    {
        let val = if negative {
            format!("-{arg}px")
        } else {
            format!("{arg}px")
        };
        return Some(vec![AstNode::decl("outline-offset", val)]);
    }
    if !negative && let Some(arg) = stem.strip_prefix("outline-") {
        if modifier.is_none() && arg.bytes().all(|b| b.is_ascii_digit()) {
            return Some(vec![
                AstNode::decl("outline-style", "var(--tw-outline-style)"),
                AstNode::decl("outline-width", format!("{arg}px")),
            ]);
        }
        if let Some(color) = theme.resolve_color_value(arg, modifier) {
            return Some(vec![AstNode::decl("outline-color", color)]);
        }
    }

    // Ring width / offset / color
    if !negative {
        if let Some(arg) = stem.strip_prefix("ring-offset-") {
            if modifier.is_none() && arg.bytes().all(|b| b.is_ascii_digit()) {
                return Some(vec![
                    AstNode::decl("--tw-ring-offset-width", format!("{arg}px")),
                    AstNode::decl(
                        "--tw-ring-offset-shadow",
                        "var(--tw-ring-inset,) 0 0 0 var(--tw-ring-offset-width) var(--tw-ring-offset-color)",
                    ),
                ]);
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("--tw-ring-offset-color", color)]);
            }
        }
        if let Some(arg) = stem.strip_prefix("ring-") {
            if modifier.is_none() && arg.bytes().all(|b| b.is_ascii_digit()) {
                return Some(vec![
                    AstNode::decl(
                        "--tw-ring-shadow",
                        format!(
                            "var(--tw-ring-inset,) 0 0 0 calc({arg}px + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor)"
                        ),
                    ),
                    AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                ]);
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("--tw-ring-color", color)]);
            }
        }
    }

    None
}

pub(super) fn compile_color_and_typography(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<Vec<AstNode>> {
    if !negative {
        // Background gradients (`bg-linear-*`, `from-*`, `via-*`, `to-*`)
        if let Some(arg) = stem.strip_prefix("bg-linear-") {
            let dir = match arg {
                "to-t" => "to top".to_owned(),
                "to-tr" => "to top right".to_owned(),
                "to-r" => "to right".to_owned(),
                "to-br" => "to bottom right".to_owned(),
                "to-b" => "to bottom".to_owned(),
                "to-bl" => "to bottom left".to_owned(),
                "to-l" => "to left".to_owned(),
                "to-tl" => "to top left".to_owned(),
                _ => match parse_candidate_value(arg)? {
                    CandidateValue::Arbitrary { value, .. } => {
                        return Some(vec![AstNode::decl(
                            "background-image",
                            format!("linear-gradient({value})"),
                        )]);
                    }
                    CandidateValue::Named(_) => return None,
                },
            };
            return Some(vec![
                AstNode::decl("--tw-gradient-position", dir.clone()),
                AstNode::at_rule(
                    "@supports",
                    "(background-image: linear-gradient(in lab, red, red))",
                    vec![AstNode::decl(
                        "--tw-gradient-position",
                        format!("{dir} in oklab"),
                    )],
                ),
                AstNode::decl(
                    "background-image",
                    "linear-gradient(var(--tw-gradient-stops))",
                ),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("from-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-sort", "--tw-gradient-from"),
                AstNode::decl("--tw-gradient-from", color),
                AstNode::decl(
                    "--tw-gradient-stops",
                    "var(--tw-gradient-via-stops, var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-to) var(--tw-gradient-to-position))",
                ),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("via-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-sort", "--tw-gradient-via"),
                AstNode::decl("--tw-gradient-via", color),
                AstNode::decl(
                    "--tw-gradient-via-stops",
                    "var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-via) var(--tw-gradient-via-position), var(--tw-gradient-to) var(--tw-gradient-to-position)",
                ),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("to-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-sort", "--tw-gradient-to"),
                AstNode::decl("--tw-gradient-to", color),
                AstNode::decl(
                    "--tw-gradient-stops",
                    "var(--tw-gradient-via-stops, var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-to) var(--tw-gradient-to-position))",
                ),
            ]);
        }

        // Background color / blend
        if let Some(arg) = stem.strip_prefix("bg-blend-")
            && modifier.is_none()
        {
            return Some(vec![AstNode::decl("background-blend-mode", arg)]);
        }
        if let Some(arg) = stem.strip_prefix("bg-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![AstNode::decl("background-color", color)]);
        }

        // Text shadow / size / color
        if let Some(arg) = stem.strip_prefix("text-shadow-")
            && theme.has_prefix("--text-shadow", arg)
        {
            return Some(vec![AstNode::decl(
                "text-shadow",
                format!("var(--text-shadow-{arg})"),
            )]);
        }
        if let Some(arg) = stem.strip_prefix("text-") {
            if theme.has_prefix("--text", arg) {
                let lh = if let Some(m) = modifier {
                    if theme.has_prefix("--leading", &m.value) {
                        format!("var(--leading-{})", m.value)
                    } else if theme.has_spacing(&m.value) {
                        theme
                            .spacing_expr(&m.value, false)
                            .unwrap_or_else(|| m.value.clone())
                    } else {
                        m.value.clone()
                    }
                } else {
                    format!("var(--tw-leading, var(--text-{arg}--line-height))")
                };
                return Some(vec![
                    AstNode::decl("font-size", format!("var(--text-{arg})")),
                    AstNode::decl("line-height", lh),
                ]);
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                let is_length = data_type.as_deref() == Some("length") || looks_like_length(&value);
                if is_length {
                    let mut out = vec![AstNode::decl("font-size", value)];
                    if let Some(m) = modifier {
                        let lh = theme
                            .spacing_expr(&m.value, false)
                            .unwrap_or_else(|| m.value.clone());
                        out.push(AstNode::decl("line-height", lh));
                    }
                    return Some(out);
                }
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("color", color)]);
            }
        }

        // Font family / weight
        if let Some(arg) = full.strip_prefix("font-") {
            if theme.has_prefix("--font-weight", arg) {
                return Some(vec![
                    AstNode::decl("--tw-font-weight", format!("var(--font-weight-{arg})")),
                    AstNode::decl("font-weight", format!("var(--font-weight-{arg})")),
                ]);
            }
            if theme.has_prefix("--font", arg) {
                return Some(vec![AstNode::decl(
                    "font-family",
                    format!("var(--font-{arg})"),
                )]);
            }
            if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
                return Some(vec![AstNode::decl("font-family", value)]);
            }
        }

        // Leading / Line-clamp / Decoration / Underline-offset / Caret / Accent / Placeholder / Fill / Stroke
        if let Some(arg) = full.strip_prefix("leading-") {
            let val = if arg == "none" {
                "1".to_owned()
            } else if theme.has_prefix("--leading", arg) {
                format!("var(--leading-{arg})")
            } else {
                resolve_spacing_arg(theme, arg, false, false)?
            };
            return Some(vec![
                AstNode::decl("--tw-leading", val.clone()),
                AstNode::decl("line-height", val),
            ]);
        }
        if let Some(arg) = full.strip_prefix("line-clamp-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::decl("overflow", "hidden"),
                AstNode::decl("display", "-webkit-box"),
                AstNode::decl("-webkit-box-orient", "vertical"),
                AstNode::decl("-webkit-line-clamp", arg),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("decoration-") {
            if modifier.is_none() && arg.bytes().all(|b| b.is_ascii_digit()) {
                return Some(vec![AstNode::decl(
                    "text-decoration-thickness",
                    format!("{arg}px"),
                )]);
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("text-decoration-color", color)]);
            }
        }
        if let Some(arg) = full.strip_prefix("underline-offset-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![AstNode::decl(
                "text-underline-offset",
                format!("{arg}px"),
            )]);
        }
        if let Some(arg) = stem.strip_prefix("caret-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![AstNode::decl("caret-color", color)]);
        }
        if let Some(arg) = stem.strip_prefix("accent-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![AstNode::decl("accent-color", color)]);
        }
        if let Some(arg) = stem.strip_prefix("placeholder-")
            && let Some(color) = theme.resolve_color_value(arg, modifier)
        {
            return Some(vec![AstNode::rule(
                "&::placeholder",
                vec![
                    AstNode::decl("--tw-sort", "placeholder-color"),
                    AstNode::decl("color", color),
                ],
            )]);
        }
        if let Some(arg) = stem.strip_prefix("fill-") {
            if arg == "none" && modifier.is_none() {
                return Some(vec![AstNode::decl("fill", "none")]);
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("fill", color)]);
            }
        }
        if let Some(arg) = stem.strip_prefix("stroke-") {
            if modifier.is_none() && arg == "none" {
                return Some(vec![AstNode::decl("stroke", "none")]);
            }
            if modifier.is_none() && arg.bytes().all(|b| b.is_ascii_digit()) {
                return Some(vec![AstNode::decl("stroke-width", arg)]);
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("stroke", color)]);
            }
        }
    }

    // Tracking & Indent (allow negative)
    if let Some(arg) = full.strip_prefix("tracking-")
        && theme.has_prefix("--tracking", arg)
    {
        let val = negate_css(&format!("var(--tracking-{arg})"), negative);
        return Some(vec![
            AstNode::decl("--tw-tracking", val.clone()),
            AstNode::decl("letter-spacing", val),
        ]);
    }
    if let Some(arg) = full.strip_prefix("indent-") {
        let val = resolve_spacing_arg(theme, arg, negative, false)?;
        return Some(vec![AstNode::decl("text-indent", val)]);
    }

    None
}

fn looks_like_length(v: &str) -> bool {
    v.ends_with("px")
        || v.ends_with("rem")
        || v.ends_with("em")
        || v.ends_with('%')
        || v.starts_with("calc(")
}

pub(super) fn compile_effects_and_misc(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<Vec<AstNode>> {
    // Opacity
    if !negative
        && modifier.is_none()
        && let Some(arg) = full.strip_prefix("opacity-")
    {
        let val = if arg.bytes().all(|b| b.is_ascii_digit()) {
            format!("{arg}%")
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            value
        } else {
            return None;
        };
        return Some(vec![AstNode::decl("opacity", val)]);
    }

    // Shadow & Inset shadow
    if !negative {
        if let Some(arg) = stem.strip_prefix("inset-shadow-") {
            if theme.has_prefix("--inset-shadow", arg) {
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-inset-shadow", format!("var(--inset-shadow-{arg})")),
                    AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                ]);
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("--tw-inset-shadow-color", color)]);
            }
        }
        if let Some(arg) = stem.strip_prefix("shadow-") {
            if arg == "none" && modifier.is_none() {
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-shadow", "0 0 #0000"),
                    AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                ]);
            }
            if modifier.is_none() && theme.has_prefix("--shadow", arg) {
                return Some(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-shadow", format!("var(--shadow-{arg})")),
                    AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                ]);
            }
            if let Some(color) = theme.resolve_color_value(arg, modifier) {
                return Some(vec![AstNode::decl("--tw-shadow-color", color)]);
            }
        }

        // Filters & Backdrop filters
        if let Some(arg) = full.strip_prefix("blur-")
            && theme.has_prefix("--blur", arg)
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-blur", format!("blur(var(--blur-{arg}))")),
                AstNode::decl("filter", FILTER_VALUE),
            ]);
        }
        if let Some(arg) = full.strip_prefix("backdrop-blur-")
            && theme.has_prefix("--blur", arg)
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-backdrop-blur", format!("blur(var(--blur-{arg}))")),
                AstNode::decl("backdrop-filter", "var(--tw-backdrop-blur,)"),
            ]);
        }
        if let Some(arg) = full.strip_prefix("brightness-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-brightness", format!("brightness({arg}%)")),
                AstNode::decl("filter", FILTER_VALUE),
            ]);
        }
        if let Some(arg) = full.strip_prefix("contrast-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-contrast", format!("contrast({arg}%)")),
                AstNode::decl("filter", FILTER_VALUE),
            ]);
        }
        if let Some(arg) = full.strip_prefix("saturate-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-saturate", format!("saturate({arg}%)")),
                AstNode::decl("filter", FILTER_VALUE),
            ]);
        }
        if let Some(arg) = full.strip_prefix("hue-rotate-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-hue-rotate", format!("hue-rotate({arg}deg)")),
                AstNode::decl("filter", FILTER_VALUE),
            ]);
        }
        if let Some(arg) = full.strip_prefix("drop-shadow-")
            && theme.has_prefix("--drop-shadow", arg)
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl(
                    "--tw-drop-shadow-size",
                    format!("drop-shadow(var(--drop-shadow-{arg}))"),
                ),
                AstNode::decl("--tw-drop-shadow", "var(--tw-drop-shadow-size)"),
                AstNode::decl("filter", FILTER_VALUE),
            ]);
        }

        // Mix blend
        if let Some(arg) = full.strip_prefix("mix-blend-") {
            return Some(vec![AstNode::decl("mix-blend-mode", arg)]);
        }

        // Transitions / Duration / Delay / Ease / Animate / Content
        if let Some(arg) = full.strip_prefix("transition-")
            && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
        {
            return Some(vec![
                AstNode::decl("transition-property", value),
                AstNode::decl(
                    "transition-timing-function",
                    "var(--tw-ease, var(--default-transition-timing-function))",
                ),
                AstNode::decl(
                    "transition-duration",
                    "var(--tw-duration, var(--default-transition-duration))",
                ),
            ]);
        }
        if let Some(arg) = full.strip_prefix("duration-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![
                AstNode::decl("--tw-duration", format!("{arg}ms")),
                AstNode::decl("transition-duration", format!("{arg}ms")),
            ]);
        }
        if let Some(arg) = full.strip_prefix("delay-")
            && arg.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(vec![AstNode::decl("transition-delay", format!("{arg}ms"))]);
        }
        if let Some(arg) = full.strip_prefix("ease-")
            && (arg == "linear" || theme.has_prefix("--ease", arg))
        {
            let val = if arg == "linear" {
                "linear".to_owned()
            } else {
                format!("var(--ease-{arg})")
            };
            return Some(vec![
                AstNode::decl("--tw-ease", val.clone()),
                AstNode::decl("transition-timing-function", val),
            ]);
        }
        if let Some(arg) = full.strip_prefix("animate-") {
            let val = if arg == "none" {
                "none".to_owned()
            } else if theme.has_prefix("--animate", arg) {
                format!("var(--animate-{arg})")
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                value
            } else {
                return None;
            };
            return Some(vec![AstNode::decl("animation", val)]);
        }
        if let Some(arg) = full.strip_prefix("content-")
            && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
        {
            return Some(vec![
                AstNode::decl("--tw-content", value),
                AstNode::decl("content", "var(--tw-content)"),
            ]);
        }
    }

    // Transforms (`translate-x-`, `translate-y-`, `scale-`, `rotate-`, `skew-x-`, `skew-y-`)
    if let Some(arg) = full.strip_prefix("translate-x-") {
        let val = if let Some(pct) = fraction_to_percent(arg, negative) {
            pct
        } else {
            resolve_spacing_arg(theme, arg, negative, false)?
        };
        return Some(vec![
            AstNode::decl("--tw-translate-x", val),
            AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
        ]);
    }
    if let Some(arg) = full.strip_prefix("translate-y-") {
        let val = if let Some(pct) = fraction_to_percent(arg, negative) {
            pct
        } else {
            resolve_spacing_arg(theme, arg, negative, false)?
        };
        return Some(vec![
            AstNode::decl("--tw-translate-y", val),
            AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
        ]);
    }
    if let Some(arg) = full.strip_prefix("scale-")
        && arg.bytes().all(|b| b.is_ascii_digit())
    {
        let val = if negative {
            format!("-{arg}%")
        } else {
            format!("{arg}%")
        };
        return Some(vec![
            AstNode::decl("--tw-scale-x", val.clone()),
            AstNode::decl("--tw-scale-y", val.clone()),
            AstNode::decl("--tw-scale-z", val),
            AstNode::decl("scale", "var(--tw-scale-x) var(--tw-scale-y)"),
        ]);
    }
    if let Some(arg) = full.strip_prefix("rotate-")
        && arg.bytes().all(|b| b.is_ascii_digit())
    {
        let val = if negative {
            format!("calc({arg}deg * -1)")
        } else {
            format!("{arg}deg")
        };
        return Some(vec![AstNode::decl("rotate", val)]);
    }
    if let Some(arg) = full.strip_prefix("skew-x-")
        && arg.bytes().all(|b| b.is_ascii_digit())
    {
        let val = if negative {
            format!("skewX(-{arg}deg)")
        } else {
            format!("skewX({arg}deg)")
        };
        return Some(vec![
            AstNode::decl("--tw-skew-x", val),
            AstNode::decl("transform", TRANSFORM_VALUE),
        ]);
    }
    if let Some(arg) = full.strip_prefix("skew-y-")
        && arg.bytes().all(|b| b.is_ascii_digit())
    {
        let val = if negative {
            format!("skewY(-{arg}deg)")
        } else {
            format!("skewY({arg}deg)")
        };
        return Some(vec![
            AstNode::decl("--tw-skew-y", val),
            AstNode::decl("transform", TRANSFORM_VALUE),
        ]);
    }

    None
}
