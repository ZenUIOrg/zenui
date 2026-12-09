//! 边框、圆角、环、颜色、排版、阴影、滤镜、变换与动画类 Tailwind 工具展开。
//!
//! 阴影、滤镜、分割线等依赖 `@property` 的工具会前置一个空 `AstNode::at_root(vec![])`
//! 节点：Tailwind 的 `@property` 登记是全局表项而非逐规则重复展开，保留空 `AtRoot`
//! 既不重复序列化注册表，又能让 `property-sort` 的 BFS 遍历形态与上游完全一致。

use crate::candidate::{CandidateModifier, CandidateValue, parse_candidate_value};
use crate::order::AstNode;

use super::effects::{is_bare_var_call, looks_like_shadow, replace_shadow_colors};
use super::static_utils::BOX_SHADOW_VALUE;
use super::{
    OpacityModifier, ThemeLookup, is_positive_integer, negate_css, resolve_opacity_modifier,
    resolve_spacing_arg,
};

pub(super) fn shadow_opacity_modifier(
    theme: &ThemeLookup,
    modifier: Option<&CandidateModifier>,
) -> Option<Option<String>> {
    let Some(m) = modifier else {
        return Some(None);
    };
    match resolve_opacity_modifier(theme, m) {
        // Tailwind 4.3.5 对阴影 `/100`、`/100%`、`/1` 仍显式发出 `--tw-*-alpha: 100%` 与 `oklab(... / 100%)`
        // 以覆盖先前规则写入的 `--tw-*-alpha`，只有常规颜色工具才短路省略 `color-mix()`。
        OpacityModifier::Opaque => Some(Some("100%".to_owned())),
        OpacityModifier::Percent(pct) => Some(Some(pct)),
        OpacityModifier::Invalid => None,
    }
}

fn resolve_text_line_height_modifier(
    theme: &ThemeLookup,
    modifier: &CandidateModifier,
) -> Option<String> {
    if modifier.arbitrary {
        let trimmed = modifier.value.trim_ascii();
        return (!trimmed.is_empty()).then(|| modifier.value.clone());
    }
    if modifier.value == "none" {
        return Some("1".to_owned());
    }
    if theme.has_prefix("--leading", &modifier.value) {
        return Some(format!("var(--leading-{})", modifier.value));
    }
    theme.spacing_expr(&modifier.value, false)
}

fn looks_like_font_weight(v: &str) -> bool {
    let trimmed = v.trim_ascii();
    if is_bare_var_call(trimmed) {
        return true;
    }
    match zenui_css::value::parse_value(trimmed) {
        Ok(zenui_css::value::CssValue::Number(n)) => n.is_finite(),
        Ok(zenui_css::value::CssValue::Calc(_)) => true,
        _ => false,
    }
}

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
        const RADIUS_BARE: &[(&str, &[&str])] = &[
            ("rounded", &["border-radius"]),
            ("rounded-ss", &["border-start-start-radius"]),
            ("rounded-se", &["border-start-end-radius"]),
            ("rounded-ee", &["border-end-end-radius"]),
            ("rounded-es", &["border-end-start-radius"]),
            ("rounded-tl", &["border-top-left-radius"]),
            ("rounded-tr", &["border-top-right-radius"]),
            ("rounded-br", &["border-bottom-right-radius"]),
            ("rounded-bl", &["border-bottom-left-radius"]),
            (
                "rounded-s",
                &["border-start-start-radius", "border-end-start-radius"],
            ),
            (
                "rounded-e",
                &["border-start-end-radius", "border-end-end-radius"],
            ),
            (
                "rounded-t",
                &["border-top-left-radius", "border-top-right-radius"],
            ),
            (
                "rounded-r",
                &["border-top-right-radius", "border-bottom-right-radius"],
            ),
            (
                "rounded-b",
                &["border-bottom-right-radius", "border-bottom-left-radius"],
            ),
            (
                "rounded-l",
                &["border-top-left-radius", "border-bottom-left-radius"],
            ),
        ];
        for &(name, props) in RADIUS_BARE {
            if full == name {
                let val = theme.resolve_var("--radius")?;
                return Some(
                    props
                        .iter()
                        .map(|&p| AstNode::decl(p, val.clone()))
                        .collect(),
                );
            }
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
        if let Some((style_p, width_p)) = match full {
            "border" => Some(("border-style", "border-width")),
            "border-t" => Some(("border-top-style", "border-top-width")),
            "border-r" => Some(("border-right-style", "border-right-width")),
            "border-b" => Some(("border-bottom-style", "border-bottom-width")),
            "border-l" => Some(("border-left-style", "border-left-width")),
            "border-x" => Some(("border-inline-style", "border-inline-width")),
            "border-y" => Some(("border-block-style", "border-block-width")),
            "border-s" => Some(("border-inline-start-style", "border-inline-start-width")),
            "border-e" => Some(("border-inline-end-style", "border-inline-end-width")),
            _ => None,
        } && modifier.is_none()
        {
            let width = theme.get_var("--default-border-width").unwrap_or("1px");
            return Some(vec![
                AstNode::decl(style_p, "var(--tw-border-style)"),
                AstNode::decl(width_p, width),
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
                if is_positive_integer(arg) {
                    return modifier.is_none().then(|| {
                        vec![
                            AstNode::decl(style_p, "var(--tw-border-style)"),
                            AstNode::decl(width_p, format!("{arg}px")),
                        ]
                    });
                }
                if let Some(CandidateValue::Arbitrary { value, data_type }) =
                    parse_candidate_value(arg)
                    && (matches!(data_type.as_deref(), Some("length" | "line-width"))
                        || (data_type.is_none() && looks_like_line_width(&value)))
                {
                    return modifier.is_none().then(|| {
                        vec![
                            AstNode::decl(style_p, "var(--tw-border-style)"),
                            AstNode::decl(width_p, value),
                        ]
                    });
                }
                if let Some(color) =
                    theme.resolve_color_value_in(&["--border-color", "--color"], arg, modifier)
                {
                    return Some(vec![AstNode::decl(color_p, color)]);
                }
            }
        }
    }

    // Divide width & color
    if !negative {
        let build_divide_x = |width: &str| {
            vec![
                AstNode::at_root(vec![]),
                AstNode::rule(
                    ":where(& > :not(:last-child))",
                    vec![
                        AstNode::decl("--tw-sort", "divide-x-width"),
                        AstNode::decl("--tw-divide-x-reverse", "0"),
                        AstNode::decl("border-inline-style", "var(--tw-border-style)"),
                        AstNode::decl(
                            "border-inline-start-width",
                            format!("calc({width} * var(--tw-divide-x-reverse))"),
                        ),
                        AstNode::decl(
                            "border-inline-end-width",
                            format!("calc({width} * calc(1 - var(--tw-divide-x-reverse)))"),
                        ),
                    ],
                ),
            ]
        };
        let build_divide_y = |width: &str| {
            vec![
                AstNode::at_root(vec![]),
                AstNode::rule(
                    ":where(& > :not(:last-child))",
                    vec![
                        AstNode::decl("--tw-sort", "divide-y-width"),
                        AstNode::decl("--tw-divide-y-reverse", "0"),
                        AstNode::decl("border-bottom-style", "var(--tw-border-style)"),
                        AstNode::decl("border-top-style", "var(--tw-border-style)"),
                        AstNode::decl(
                            "border-top-width",
                            format!("calc({width} * var(--tw-divide-y-reverse))"),
                        ),
                        AstNode::decl(
                            "border-bottom-width",
                            format!("calc({width} * calc(1 - var(--tw-divide-y-reverse)))"),
                        ),
                    ],
                ),
            ]
        };
        if full == "divide-x" && modifier.is_none() {
            let width = theme.get_var("--default-border-width").unwrap_or("1px");
            return Some(build_divide_x(width));
        }
        if full == "divide-y" && modifier.is_none() {
            let width = theme.get_var("--default-border-width").unwrap_or("1px");
            return Some(build_divide_y(width));
        }
        if let Some(arg) = stem.strip_prefix("divide-x-")
            && modifier.is_none()
            && is_positive_integer(arg)
        {
            return Some(build_divide_x(&format!("{arg}px")));
        }
        if let Some(arg) = stem.strip_prefix("divide-y-")
            && modifier.is_none()
            && is_positive_integer(arg)
        {
            return Some(build_divide_y(&format!("{arg}px")));
        }
        if let Some(arg) = stem.strip_prefix("divide-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--divide-color", "--color"], arg, modifier)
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
    {
        let val = if is_positive_integer(arg) {
            if negative {
                format!("-{arg}px")
            } else {
                format!("{arg}px")
            }
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            negate_css(&value, negative)
        } else {
            return None;
        };
        return Some(vec![AstNode::decl("outline-offset", val)]);
    }
    if !negative && full == "outline" && modifier.is_none() {
        let width = theme.get_var("--default-outline-width").unwrap_or("1px");
        return Some(vec![
            AstNode::decl("outline-style", "var(--tw-outline-style)"),
            AstNode::decl("outline-width", width),
        ]);
    }
    if !negative && let Some(arg) = stem.strip_prefix("outline-") {
        if is_positive_integer(arg) {
            return modifier.is_none().then(|| {
                vec![
                    AstNode::decl("outline-style", "var(--tw-outline-style)"),
                    AstNode::decl("outline-width", format!("{arg}px")),
                ]
            });
        }
        if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            && (matches!(
                data_type.as_deref(),
                Some("length" | "number" | "percentage")
            ) || (data_type.is_none()
                && (looks_like_length(&value)
                    || looks_like_number(&value)
                    || looks_like_percentage(&value))))
        {
            return modifier.is_none().then(|| {
                vec![
                    AstNode::decl("outline-style", "var(--tw-outline-style)"),
                    AstNode::decl("outline-width", value),
                ]
            });
        }
        if let Some(color) =
            theme.resolve_color_value_in(&["--outline-color", "--color"], arg, modifier)
        {
            return Some(vec![AstNode::decl("outline-color", color)]);
        }
    }

    // Ring width / offset / color
    if !negative {
        if full == "ring" && modifier.is_none() {
            let width = theme.get_var("--default-ring-width").unwrap_or("1px");
            return Some(vec![
                AstNode::decl(
                    "--tw-ring-shadow",
                    format!(
                        "var(--tw-ring-inset,) 0 0 0 calc({width} + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor)"
                    ),
                ),
                AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("ring-offset-") {
            if is_positive_integer(arg) {
                return modifier.is_none().then(|| {
                    vec![
                        AstNode::decl("--tw-ring-offset-width", format!("{arg}px")),
                        AstNode::decl(
                            "--tw-ring-offset-shadow",
                            "var(--tw-ring-inset,) 0 0 0 var(--tw-ring-offset-width) var(--tw-ring-offset-color)",
                        ),
                    ]
                });
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
                && (data_type.as_deref() == Some("length")
                    || (data_type.is_none() && looks_like_length(&value)))
            {
                return modifier.is_none().then(|| {
                    vec![
                        AstNode::decl("--tw-ring-offset-width", value),
                        AstNode::decl(
                            "--tw-ring-offset-shadow",
                            "var(--tw-ring-inset,) 0 0 0 var(--tw-ring-offset-width) var(--tw-ring-offset-color)",
                        ),
                    ]
                });
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--ring-offset-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl("--tw-ring-offset-color", color)]);
            }
        }
        if let Some(arg) = stem.strip_prefix("ring-") {
            if is_positive_integer(arg) {
                return modifier.is_none().then(|| {
                    vec![
                        AstNode::decl(
                            "--tw-ring-shadow",
                            format!(
                                "var(--tw-ring-inset,) 0 0 0 calc({arg}px + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor)"
                            ),
                        ),
                        AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                    ]
                });
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
                && (data_type.as_deref() == Some("length")
                    || (data_type.is_none() && looks_like_length(&value)))
            {
                return modifier.is_none().then(|| {
                    vec![
                        AstNode::decl(
                            "--tw-ring-shadow",
                            format!(
                                "var(--tw-ring-inset,) 0 0 0 calc({value} + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor)"
                            ),
                        ),
                        AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                    ]
                });
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--ring-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl("--tw-ring-color", color)]);
            }
        }
    }

    None
}

fn resolve_gradient_interpolation_modifier(modifier: Option<&CandidateModifier>) -> Option<String> {
    let Some(m) = modifier else {
        return Some("in oklab".to_owned());
    };
    let trimmed = m.value.trim_ascii();
    if trimmed.is_empty() {
        return None;
    }
    if m.arbitrary {
        return Some(trimmed.to_owned());
    }
    match trimmed {
        "longer" | "shorter" | "increasing" | "decreasing" => {
            Some(format!("in oklch {trimmed} hue"))
        }
        "srgb" | "srgb-linear" | "display-p3" | "a98-rgb" | "prophoto-rgb" | "rec2020" | "lab"
        | "oklab" | "xyz" | "xyz-d50" | "xyz-d65" | "hsl" | "hwb" | "lch" | "oklch" => {
            Some(format!("in {trimmed}"))
        }
        _ => None,
    }
}

pub(super) fn compile_color_and_typography(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<Vec<AstNode>> {
    // Background linear gradients（支持方向、角度、负角度与插值空间修饰符）
    if let Some(arg) = stem.strip_prefix("bg-linear-") {
        if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg) {
            if modifier.is_some() {
                return None;
            }
            let is_angle = data_type.as_deref() == Some("angle")
                || (data_type.is_none() && looks_like_css_angle(&value));
            let final_val = if negative {
                if !is_angle {
                    return None;
                }
                negate_css(&value, true)
            } else {
                value
            };
            return Some(vec![
                AstNode::decl("--tw-gradient-position", final_val.clone()),
                AstNode::decl(
                    "background-image",
                    format!("linear-gradient(var(--tw-gradient-stops,{final_val}))"),
                ),
            ]);
        }
        let dir = match arg {
            "to-t" if !negative => "to top".to_owned(),
            "to-tr" if !negative => "to top right".to_owned(),
            "to-r" if !negative => "to right".to_owned(),
            "to-br" if !negative => "to bottom right".to_owned(),
            "to-b" if !negative => "to bottom".to_owned(),
            "to-bl" if !negative => "to bottom left".to_owned(),
            "to-l" if !negative => "to left".to_owned(),
            "to-tl" if !negative => "to top left".to_owned(),
            _ if is_positive_integer(arg) => {
                if negative {
                    format!("calc({arg}deg * -1)")
                } else {
                    format!("{arg}deg")
                }
            }
            _ => return None,
        };
        let interp = resolve_gradient_interpolation_modifier(modifier)?;
        return Some(vec![
            AstNode::decl("--tw-gradient-position", dir.clone()),
            AstNode::at_rule(
                "@supports",
                "(background-image: linear-gradient(in lab, red, red))",
                vec![AstNode::decl(
                    "--tw-gradient-position",
                    format!("{dir} {interp}"),
                )],
            ),
            AstNode::decl(
                "background-image",
                "linear-gradient(var(--tw-gradient-stops))",
            ),
        ]);
    }
    if !negative {
        if let Some(arg) = stem.strip_prefix("from-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--background-color", "--color"], arg, modifier)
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
            && let Some(color) =
                theme.resolve_color_value_in(&["--background-color", "--color"], arg, modifier)
        {
            return Some(vec![
                AstNode::at_root(vec![]),
                AstNode::decl("--tw-sort", "--tw-gradient-via"),
                AstNode::decl("--tw-gradient-via", color),
                AstNode::decl(
                    "--tw-gradient-via-stops",
                    "var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-via) var(--tw-gradient-via-position), var(--tw-gradient-to) var(--tw-gradient-to-position)",
                ),
                AstNode::decl("--tw-gradient-stops", "var(--tw-gradient-via-stops)"),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("to-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--background-color", "--color"], arg, modifier)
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

        // Background color / image / blend
        if let Some(arg) = stem.strip_prefix("bg-blend-")
            && modifier.is_none()
            && is_background_blend_mode(arg)
        {
            return Some(vec![AstNode::decl("background-blend-mode", arg)]);
        }
        if let Some(arg) = stem.strip_prefix("bg-") {
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                if matches!(data_type.as_deref(), Some("image" | "url"))
                    || (data_type.is_none() && looks_like_image(&value))
                {
                    return modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-image", value)]);
                }
                if matches!(data_type.as_deref(), Some("length" | "size" | "bg-size"))
                    || (data_type.is_none() && looks_like_bg_size(&value))
                {
                    return modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-size", value)]);
                }
                if matches!(data_type.as_deref(), Some("position" | "percentage"))
                    || (data_type.is_none() && looks_like_bg_position(&value))
                {
                    return modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-position", value)]);
                }
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--background-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl("background-color", color)]);
            }
        }

        // Text shadow / size / color
        if let Some(arg) = stem.strip_prefix("text-shadow-") {
            if arg == "none" && modifier.is_none() {
                return Some(vec![AstNode::decl("text-shadow", "none")]);
            }
            if let Some(raw_shadow) = theme.get_prefix("--text-shadow", arg) {
                let alpha = shadow_opacity_modifier(theme, modifier)?;
                let mut nodes = Vec::new();
                if let Some(ref pct) = alpha {
                    nodes.push(AstNode::decl("--tw-text-shadow-alpha", pct.clone()));
                }
                nodes.push(AstNode::decl(
                    "text-shadow",
                    replace_shadow_colors(raw_shadow, "--tw-text-shadow-color", alpha.as_deref()),
                ));
                return Some(nodes);
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
                && (data_type.as_deref() == Some("shadow")
                    || (arg.starts_with('(') && data_type.is_none())
                    || (data_type.is_none()
                        && (is_bare_var_call(&value) || looks_like_shadow(&value))))
            {
                let alpha = shadow_opacity_modifier(theme, modifier)?;
                let mut nodes = Vec::new();
                if let Some(ref pct) = alpha {
                    nodes.push(AstNode::decl("--tw-text-shadow-alpha", pct.clone()));
                }
                let expr = if is_bare_var_call(&value) {
                    value.trim_ascii().to_owned()
                } else {
                    replace_shadow_colors(&value, "--tw-text-shadow-color", alpha.as_deref())
                };
                nodes.push(AstNode::decl("text-shadow", expr));
                return Some(nodes);
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--text-shadow-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl(
                    "--tw-text-shadow-color",
                    format!(
                        "color-mix(in oklab, {color} var(--tw-text-shadow-alpha), transparent)"
                    ),
                )]);
            }
        }
        if let Some(arg) = stem.strip_prefix("text-") {
            if theme.has_prefix("--text", arg) {
                let lh = if let Some(m) = modifier {
                    resolve_text_line_height_modifier(theme, m)?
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
                let is_font_size = matches!(
                    data_type.as_deref(),
                    Some("length" | "percentage" | "size" | "absolute-size" | "relative-size")
                ) || (data_type.is_none() && looks_like_text_size(&value));
                if is_font_size {
                    let mut out = vec![AstNode::decl("font-size", value)];
                    if let Some(m) = modifier {
                        let lh = resolve_text_line_height_modifier(theme, m)?;
                        out.push(AstNode::decl("line-height", lh));
                    }
                    return Some(out);
                }
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--text-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl("color", color)]);
            }
        }

        // Font family / weight（拒绝任何 `/modifier`，与 Tailwind 4.3.5 一致）
        if let Some(arg) = stem.strip_prefix("font-") {
            if modifier.is_some() {
                return None;
            }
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
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                if matches!(data_type.as_deref(), Some("number" | "integer"))
                    || (arg.starts_with('(') && data_type.is_none())
                    || (data_type.is_none() && looks_like_font_weight(&value))
                {
                    return Some(vec![
                        AstNode::decl("--tw-font-weight", value.clone()),
                        AstNode::decl("font-weight", value),
                    ]);
                }
                if data_type.is_none()
                    || matches!(data_type.as_deref(), Some("generic-name" | "family-name"))
                {
                    return Some(vec![AstNode::decl("font-family", value)]);
                }
                return None;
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
        if let Some(arg) = full.strip_prefix("line-clamp-") {
            if arg == "none" {
                return Some(vec![
                    AstNode::decl("overflow", "visible"),
                    AstNode::decl("display", "block"),
                    AstNode::decl("-webkit-box-orient", "horizontal"),
                    AstNode::decl("-webkit-line-clamp", "unset"),
                ]);
            }
            let clamp_val = if is_positive_integer(arg) {
                arg.to_owned()
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                value
            } else {
                return None;
            };
            return Some(vec![
                AstNode::decl("overflow", "hidden"),
                AstNode::decl("display", "-webkit-box"),
                AstNode::decl("-webkit-box-orient", "vertical"),
                AstNode::decl("-webkit-line-clamp", clamp_val),
            ]);
        }
        if let Some(arg) = stem.strip_prefix("decoration-") {
            if is_positive_integer(arg) {
                return modifier.is_none().then(|| {
                    vec![AstNode::decl(
                        "text-decoration-thickness",
                        format!("{arg}px"),
                    )]
                });
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
                && (matches!(data_type.as_deref(), Some("length" | "percentage"))
                    || (data_type.is_none()
                        && (looks_like_length(&value) || looks_like_percentage(&value))))
            {
                return modifier
                    .is_none()
                    .then(|| vec![AstNode::decl("text-decoration-thickness", value)]);
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--text-decoration-color", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl("text-decoration-color", color)]);
            }
        }
        if let Some(arg) = stem.strip_prefix("caret-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--caret-color", "--color"], arg, modifier)
        {
            return Some(vec![AstNode::decl("caret-color", color)]);
        }
        if let Some(arg) = stem.strip_prefix("accent-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--accent-color", "--color"], arg, modifier)
        {
            return Some(vec![AstNode::decl("accent-color", color)]);
        }
        if let Some(arg) = stem.strip_prefix("placeholder-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--placeholder-color", "--color"], arg, modifier)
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
            if let Some(color) = theme.resolve_color_value_in(&["--fill", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl("fill", color)]);
            }
        }
        if let Some(arg) = stem.strip_prefix("stroke-") {
            if arg == "none" {
                return modifier
                    .is_none()
                    .then(|| vec![AstNode::decl("stroke", "none")]);
            }
            if is_positive_integer(arg) {
                return modifier
                    .is_none()
                    .then(|| vec![AstNode::decl("stroke-width", arg)]);
            }
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
                && (matches!(
                    data_type.as_deref(),
                    Some("length" | "number" | "percentage")
                ) || (data_type.is_none()
                    && (looks_like_length(&value)
                        || looks_like_number(&value)
                        || looks_like_percentage(&value))))
            {
                return modifier
                    .is_none()
                    .then(|| vec![AstNode::decl("stroke-width", value)]);
            }
            if let Some(color) =
                theme.resolve_color_value_in(&["--stroke", "--color"], arg, modifier)
            {
                return Some(vec![AstNode::decl("stroke", color)]);
            }
        }
    }

    // Underline-offset（允许负值、auto 与任意值）
    if modifier.is_none()
        && let Some(arg) = stem.strip_prefix("underline-offset-")
    {
        let val = if arg == "auto" && !negative {
            "auto".to_owned()
        } else if is_positive_integer(arg) {
            if negative {
                format!("calc({arg}px * -1)")
            } else {
                format!("{arg}px")
            }
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            negate_css(&value, negative)
        } else {
            return None;
        };
        return Some(vec![AstNode::decl("text-underline-offset", val)]);
    }

    // Tracking & Indent (allow negative; tracking supports arbitrary values)
    if modifier.is_none()
        && let Some(arg) = stem.strip_prefix("tracking-")
    {
        let val = if theme.has_prefix("--tracking", arg) {
            negate_css(&format!("var(--tracking-{arg})"), negative)
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            negate_css(&value, negative)
        } else {
            return None;
        };
        return Some(vec![
            AstNode::decl("--tw-tracking", val.clone()),
            AstNode::decl("letter-spacing", val),
        ]);
    }
    if modifier.is_none()
        && let Some(arg) = stem.strip_prefix("indent-")
    {
        let val = resolve_spacing_arg(theme, arg, negative, false)?;
        return Some(vec![AstNode::decl("text-indent", val)]);
    }

    None
}

fn is_background_blend_mode(s: &str) -> bool {
    matches!(
        s,
        "normal"
            | "multiply"
            | "screen"
            | "overlay"
            | "darken"
            | "lighten"
            | "color-dodge"
            | "color-burn"
            | "hard-light"
            | "soft-light"
            | "difference"
            | "exclusion"
            | "hue"
            | "saturation"
            | "color"
            | "luminosity"
    )
}

pub(super) fn is_mix_blend_mode(s: &str) -> bool {
    is_background_blend_mode(s) || matches!(s, "plus-darker" | "plus-lighter")
}

fn is_css_length_item(v: &zenui_css::value::CssValue) -> bool {
    use zenui_css::value::CssValue;

    match v {
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => true,
        CssValue::Dimension { value, unit } => {
            value.is_finite()
                && matches!(
                    unit.as_str(),
                    "px" | "pt"
                        | "pc"
                        | "in"
                        | "cm"
                        | "mm"
                        | "q"
                        | "em"
                        | "rem"
                        | "ex"
                        | "rex"
                        | "cap"
                        | "rcap"
                        | "ch"
                        | "rch"
                        | "ic"
                        | "ric"
                        | "lh"
                        | "rlh"
                        | "vw"
                        | "vh"
                        | "vi"
                        | "vb"
                        | "vmin"
                        | "vmax"
                        | "svw"
                        | "svh"
                        | "svi"
                        | "svb"
                        | "svmin"
                        | "svmax"
                        | "lvw"
                        | "lvh"
                        | "lvi"
                        | "lvb"
                        | "lvmin"
                        | "lvmax"
                        | "dvw"
                        | "dvh"
                        | "dvi"
                        | "dvb"
                        | "dvmin"
                        | "dvmax"
                        | "cqw"
                        | "cqh"
                        | "cqi"
                        | "cqb"
                        | "cqmin"
                        | "cqmax"
                )
        }
        _ => false,
    }
}

fn looks_like_length(v: &str) -> bool {
    zenui_css::value::parse_value(v.trim_ascii())
        .map(|parsed| is_css_length_item(&parsed))
        .unwrap_or(false)
}

fn looks_like_number(v: &str) -> bool {
    matches!(
        zenui_css::value::parse_value(v.trim_ascii()),
        Ok(zenui_css::value::CssValue::Number(n)) if n.is_finite()
    )
}

fn looks_like_percentage(v: &str) -> bool {
    matches!(
        zenui_css::value::parse_value(v.trim_ascii()),
        Ok(zenui_css::value::CssValue::Percentage(p)) if p.is_finite()
    )
}

/// 匹配 Tailwind 4.3.5 `isLineWidth`：空白分隔的 1 项或多项 `<length> | <number> | thin | medium | thick`。
fn looks_like_line_width(v: &str) -> bool {
    use zenui_css::value::{CssValue, ListSeparator, parse_value};

    let is_item = |item: &CssValue| -> bool {
        is_css_length_item(item)
            || matches!(item, CssValue::Number(n) if n.is_finite())
            || matches!(
                item,
                CssValue::Ident(s)
                    if s.eq_ignore_ascii_case("thin")
                        || s.eq_ignore_ascii_case("medium")
                        || s.eq_ignore_ascii_case("thick")
            )
    };
    let Ok(parsed) = parse_value(v.trim_ascii()) else {
        return false;
    };
    match parsed {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => !items.is_empty() && items.iter().all(is_item),
        other => is_item(&other),
    }
}

/// 匹配 Tailwind 4.3.5 `text-*` 字号推导：`<length> | <percentage> | <absolute-size> | <relative-size>`。
fn looks_like_text_size(v: &str) -> bool {
    use zenui_css::value::{CssValue, parse_value};

    let Ok(parsed) = parse_value(v.trim_ascii()) else {
        return false;
    };
    is_css_length_item(&parsed)
        || matches!(parsed, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            parsed,
            CssValue::Ident(s)
                if matches!(
                    s.to_ascii_lowercase().as_str(),
                    "xx-small"
                        | "x-small"
                        | "small"
                        | "medium"
                        | "large"
                        | "x-large"
                        | "xx-large"
                        | "xxx-large"
                        | "larger"
                        | "smaller"
                )
        )
}

fn looks_like_css_angle(v: &str) -> bool {
    use zenui_css::value::{CalcExpr, CssValue, Unit, parse_value};

    fn calc_has_angle(expr: &CalcExpr) -> bool {
        match expr {
            CalcExpr::Dimension { unit, .. } => {
                matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad)
            }
            CalcExpr::Neg(a) => calc_has_angle(a),
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => calc_has_angle(a) || calc_has_angle(b),
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => xs.iter().any(calc_has_angle),
            CalcExpr::Clamp(a, b, c) => calc_has_angle(a) || calc_has_angle(b) || calc_has_angle(c),
            CalcExpr::Number(_) | CalcExpr::Percentage(_) | CalcExpr::Var { .. } => false,
        }
    }

    match parse_value(v.trim_ascii()) {
        Ok(CssValue::Dimension { value, unit }) => {
            value.is_finite() && matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad)
        }
        Ok(CssValue::Calc(expr)) => calc_has_angle(&expr),
        _ => false,
    }
}

fn looks_like_image(v: &str) -> bool {
    let lower = v.trim_ascii().to_ascii_lowercase();
    lower.starts_with("url(")
        || lower.starts_with("linear-gradient(")
        || lower.starts_with("radial-gradient(")
        || lower.starts_with("conic-gradient(")
        || lower.starts_with("repeating-linear-gradient(")
        || lower.starts_with("repeating-radial-gradient(")
        || lower.starts_with("repeating-conic-gradient(")
        || lower.starts_with("image-set(")
}

fn looks_like_bg_size(v: &str) -> bool {
    use zenui_css::value::{CssValue, ListSeparator, parse_value};

    let Ok(parsed) = parse_value(v.trim_ascii()) else {
        return false;
    };
    let is_auto =
        |item: &CssValue| matches!(item, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto"));
    let is_size_item = |item: &CssValue| {
        is_auto(item)
            || is_css_length_item(item)
            || matches!(item, CssValue::Percentage(p) if p.is_finite())
    };
    match parsed {
        CssValue::Ident(ref s) => {
            s.eq_ignore_ascii_case("cover")
                || s.eq_ignore_ascii_case("contain")
                || s.eq_ignore_ascii_case("auto")
        }
        CssValue::List {
            separator: ListSeparator::Space,
            ref items,
        } => items.len() == 2 && items.iter().any(is_auto) && items.iter().all(is_size_item),
        _ => false,
    }
}

fn looks_like_bg_position(v: &str) -> bool {
    use zenui_css::value::{CssValue, ListSeparator, parse_value};

    let Ok(parsed) = parse_value(v.trim_ascii()) else {
        return false;
    };
    let is_pos_item = |item: &CssValue| {
        is_css_length_item(item)
            || matches!(item, CssValue::Percentage(p) if p.is_finite())
            || matches!(
                item,
                CssValue::Ident(s)
                    if matches!(
                        s.to_ascii_lowercase().as_str(),
                        "top" | "bottom" | "left" | "right" | "center"
                    )
            )
    };
    match parsed {
        CssValue::List {
            separator: ListSeparator::Space,
            ref items,
        } => (1..=4).contains(&items.len()) && items.iter().all(is_pos_item),
        ref other => is_pos_item(other),
    }
}
