//! 边框、圆角、环、颜色、排版、阴影、滤镜、变换与动画类 Tailwind 工具展开。
//!
//! 阴影、滤镜、分割线等依赖 `@property` 的工具会前置一个空 `AstNode::at_root(vec![])`
//! 节点：Tailwind 的 `@property` 登记是全局表项而非逐规则重复展开，保留空 `AtRoot`
//! 既不重复序列化注册表，又能让 `property-sort` 的 BFS 遍历形态与上游完全一致。

use crate::candidate::{CandidateModifier, CandidateValue, parse_candidate_value};
use crate::order::AstNode;

use super::effects::{is_arbitrary_shadow_color, push_shadow_decls};
use super::infer::infer_data_type;
use super::static_utils::BOX_SHADOW_VALUE;
use super::{
    CompiledUtility, OpacityModifier, ThemeLookup, apply_color_modifier, is_positive_integer,
    is_valid_spacing_multiplier, negate_css, resolve_arbitrary_opacity_modifier,
    resolve_spacing_values_in, single_prop_compiled, strip_utility_prefix,
};

pub(super) fn shadow_opacity_modifier(
    modifier: Option<&CandidateModifier>,
) -> Option<Option<String>> {
    let Some(m) = modifier else {
        return Some(None);
    };
    let trimmed = m.value.trim_ascii();
    if trimmed.is_empty() {
        return None;
    }
    if !m.arbitrary {
        // Tailwind 4.3.5 阴影透明度修饰符仅接受数值百分比，不查询 `--opacity-*` 主题命名空间。
        return is_valid_spacing_multiplier(trimmed).then(|| Some(format!("{trimmed}%")));
    }
    match resolve_arbitrary_opacity_modifier(trimmed) {
        // Tailwind 4.3.5 对阴影 `/[100%]`、`/`、`/[1]` 仍显式发出 `--tw-*-alpha: 100%` 与 `oklab(... / 100%)`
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
    if let Some(val) = theme.resolve_prefix("--leading", &modifier.value) {
        return Some(val);
    }
    if theme.vars.contains_key("--spacing") && is_valid_spacing_multiplier(&modifier.value) {
        return Some(match modifier.value.as_str() {
            "0" => "0px".to_owned(),
            "1" => "var(--spacing)".to_owned(),
            n => format!("calc(var(--spacing) * {n})"),
        });
    }
    if modifier.value == "none" {
        return Some("1".to_owned());
    }
    None
}

fn resolve_radius_arg(theme: &ThemeLookup, arg: &str) -> Option<String> {
    match parse_candidate_value(arg)? {
        CandidateValue::Named(n) => {
            theme
                .resolve_prefix("--radius", &n)
                .or_else(|| match n.as_str() {
                    "none" => Some("0".to_owned()),
                    "full" => Some("calc(infinity * 1px)".to_owned()),
                    _ => None,
                })
        }
        CandidateValue::Arbitrary { value, .. } => Some(value),
    }
}

pub(super) fn compile_borders_and_rings(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
    out: &mut Vec<CompiledUtility>,
) {
    // Border radius（不早退，允许 `rounded-t` / `rounded-t-md` 同时命中 `--radius-t*`）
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
            if full == name
                && let Some(val) = theme.resolve_var("--radius")
            {
                out.push(CompiledUtility::single(
                    props
                        .iter()
                        .map(|&p| AstNode::decl(p, val.clone()))
                        .collect(),
                ));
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
            if let Some(arg) = strip_utility_prefix(full, prefix)
                && let Some(val) = resolve_radius_arg(theme, arg)
            {
                out.push(CompiledUtility::single(
                    props
                        .iter()
                        .map(|&p| AstNode::decl(p, val.clone()))
                        .collect(),
                ));
            }
        }
    }

    // Border width & color（不早退，允许 `border-t-2` 同时命中 `border-t` 与 `border`）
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
            "border-bs" => Some(("border-block-start-style", "border-block-start-width")),
            "border-be" => Some(("border-block-end-style", "border-block-end-width")),
            _ => None,
        } && modifier.is_none()
        {
            let width = theme.get_var("--default-border-width").unwrap_or("1px");
            out.push(CompiledUtility::single(vec![
                AstNode::decl(style_p, "var(--tw-border-style)"),
                AstNode::decl(width_p, width),
            ]));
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
                "border-bs-",
                "border-block-start-style",
                "border-block-start-width",
                "border-block-start-color",
            ),
            (
                "border-be-",
                "border-block-end-style",
                "border-block-end-width",
                "border-block-end-color",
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
            if let Some(arg) = strip_utility_prefix(stem, prefix) {
                if let Some(CandidateValue::Arbitrary { value, data_type }) =
                    parse_candidate_value(arg)
                {
                    if matches!(
                        data_type.as_deref().or_else(|| {
                            infer_data_type(&value, &["color", "line-width", "length"])
                        }),
                        Some("line-width" | "length")
                    ) {
                        if modifier.is_none() {
                            out.push(CompiledUtility::single(vec![
                                AstNode::decl(style_p, "var(--tw-border-style)"),
                                AstNode::decl(width_p, value),
                            ]));
                        }
                    } else if let Some(color) =
                        theme.resolve_color_value_in(&["--border-color", "--color"], arg, modifier)
                    {
                        out.push(CompiledUtility::single(vec![AstNode::decl(color_p, color)]));
                    }
                    continue;
                }
                if let Some(color) =
                    theme.color_expr_in(&["--border-color", "--color"], arg, modifier)
                {
                    out.push(CompiledUtility::single(vec![AstNode::decl(color_p, color)]));
                } else if modifier.is_none() {
                    if let Some(width) = theme.resolve_prefix("--border-width", arg) {
                        out.push(CompiledUtility::single(vec![
                            AstNode::decl(style_p, "var(--tw-border-style)"),
                            AstNode::decl(width_p, width),
                        ]));
                    } else if is_positive_integer(arg) {
                        out.push(CompiledUtility::single(vec![
                            AstNode::decl(style_p, "var(--tw-border-style)"),
                            AstNode::decl(width_p, format!("{arg}px")),
                        ]));
                    }
                }
            }
        }
    }

    // Divide width & color（不早退，且颜色命名空间按 Tailwind 4.3.5 顺序查 `--divide-color`/`--border-color`/`--color`）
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
            out.push(CompiledUtility::single(build_divide_x(width)));
        }
        if full == "divide-y" && modifier.is_none() {
            let width = theme.get_var("--default-border-width").unwrap_or("1px");
            out.push(CompiledUtility::single(build_divide_y(width)));
        }
        if let Some(arg) = strip_utility_prefix(stem, "divide-x-")
            && modifier.is_none()
            && let Some(width) = match parse_candidate_value(arg) {
                Some(CandidateValue::Arbitrary { value, .. }) => Some(value),
                Some(CandidateValue::Named(n)) => theme
                    .resolve_namespaces(&["--divide-width", "--border-width"], &n)
                    .or_else(|| is_positive_integer(&n).then(|| format!("{n}px"))),
                None => None,
            }
        {
            out.push(CompiledUtility::single(build_divide_x(&width)));
        }
        if let Some(arg) = strip_utility_prefix(stem, "divide-y-")
            && modifier.is_none()
            && let Some(width) = match parse_candidate_value(arg) {
                Some(CandidateValue::Arbitrary { value, .. }) => Some(value),
                Some(CandidateValue::Named(n)) => theme
                    .resolve_namespaces(&["--divide-width", "--border-width"], &n)
                    .or_else(|| is_positive_integer(&n).then(|| format!("{n}px"))),
                None => None,
            }
        {
            out.push(CompiledUtility::single(build_divide_y(&width)));
        }
        if let Some(arg) = strip_utility_prefix(stem, "divide-")
            && let Some(color) = theme.resolve_color_value_in(
                &["--divide-color", "--border-color", "--color"],
                arg,
                modifier,
            )
        {
            out.push(CompiledUtility::single(vec![AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "divide-color"),
                    AstNode::decl("border-color", color),
                ],
            )]));
        }
    }

    // Outline width / offset / color（不早退，允许 `outline-offset-2` 同时命中 `--outline-color-offset-2`）
    if let Some(arg) = strip_utility_prefix(stem, "outline-offset-")
        && modifier.is_none()
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--outline-offset", &n) {
                    Some(negate_css(&v, negative))
                } else if is_positive_integer(&n) {
                    Some(if negative {
                        format!("-{n}px")
                    } else {
                        format!("{n}px")
                    })
                } else {
                    None
                }
            }
        })
    {
        out.push(CompiledUtility::single(vec![AstNode::decl(
            "outline-offset",
            val,
        )]));
    }
    if !negative && full == "outline" && modifier.is_none() {
        let width = theme.get_var("--default-outline-width").unwrap_or("1px");
        out.push(CompiledUtility::single(vec![
            AstNode::decl("outline-style", "var(--tw-outline-style)"),
            AstNode::decl("outline-width", width),
        ]));
    }
    if !negative && let Some(arg) = strip_utility_prefix(stem, "outline-") {
        if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg) {
            if matches!(
                data_type.as_deref().or_else(|| {
                    infer_data_type(&value, &["color", "length", "number", "percentage"])
                }),
                Some("length" | "number" | "percentage")
            ) {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::decl("outline-style", "var(--tw-outline-style)"),
                        AstNode::decl("outline-width", value),
                    ]));
                }
            } else if let Some(color) =
                theme.resolve_color_value_in(&["--outline-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "outline-color",
                    color,
                )]));
            }
        } else if let Some(color) =
            theme.color_expr_in(&["--outline-color", "--color"], arg, modifier)
        {
            out.push(CompiledUtility::single(vec![AstNode::decl(
                "outline-color",
                color,
            )]));
        } else if modifier.is_none() {
            if let Some(width) = theme.resolve_prefix("--outline-width", arg) {
                out.push(CompiledUtility::single(vec![
                    AstNode::decl("outline-style", "var(--tw-outline-style)"),
                    AstNode::decl("outline-width", width),
                ]));
            } else if is_positive_integer(arg) {
                out.push(CompiledUtility::single(vec![
                    AstNode::decl("outline-style", "var(--tw-outline-style)"),
                    AstNode::decl("outline-width", format!("{arg}px")),
                ]));
            }
        }
    }

    // Ring width / offset / color（`ring-offset-*` 宽度命中时不回落至颜色分支；不早退以兼容 `--ring-color-offset-*`）
    if !negative {
        if full == "ring" && modifier.is_none() {
            let width = theme.get_var("--default-ring-width").unwrap_or("1px");
            out.push(CompiledUtility::single(vec![
                AstNode::decl(
                    "--tw-ring-shadow",
                    format!(
                        "var(--tw-ring-inset, ) 0 0 0 calc({width} + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor)"
                    ),
                ),
                AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
            ]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "ring-offset-") {
            let build_offset = |w: String| {
                vec![
                    AstNode::decl("--tw-ring-offset-width", w),
                    AstNode::decl(
                        "--tw-ring-offset-shadow",
                        "var(--tw-ring-inset, ) 0 0 0 var(--tw-ring-offset-width) var(--tw-ring-offset-color)",
                    ),
                ]
            };
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                if data_type
                    .as_deref()
                    .or_else(|| infer_data_type(&value, &["color", "length"]))
                    == Some("length")
                {
                    if modifier.is_none() {
                        out.push(CompiledUtility::single(build_offset(value)));
                    }
                } else if let Some(color) =
                    theme.resolve_color_value_in(&["--ring-offset-color", "--color"], arg, modifier)
                {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "--tw-ring-offset-color",
                        color,
                    )]));
                }
            } else if let Some(width) = theme.resolve_prefix("--ring-offset-width", arg) {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(build_offset(width)));
                }
            } else if is_positive_integer(arg) {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(build_offset(format!("{arg}px"))));
                }
            } else if let Some(color) =
                theme.color_expr_in(&["--ring-offset-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "--tw-ring-offset-color",
                    color,
                )]));
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "ring-") {
            let build_ring = |width: String| {
                vec![
                    AstNode::decl(
                        "--tw-ring-shadow",
                        format!(
                            "var(--tw-ring-inset, ) 0 0 0 calc({width} + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor)"
                        ),
                    ),
                    AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
                ]
            };
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                if data_type
                    .as_deref()
                    .or_else(|| infer_data_type(&value, &["color", "length"]))
                    == Some("length")
                {
                    if modifier.is_none() {
                        out.push(CompiledUtility::single(build_ring(value)));
                    }
                } else if let Some(color) =
                    theme.resolve_color_value_in(&["--ring-color", "--color"], arg, modifier)
                {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "--tw-ring-color",
                        color,
                    )]));
                }
            } else if let Some(color) =
                theme.color_expr_in(&["--ring-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "--tw-ring-color",
                    color,
                )]));
            } else if modifier.is_none() {
                if let Some(width) = theme.resolve_prefix("--ring-width", arg) {
                    out.push(CompiledUtility::single(build_ring(width)));
                } else if is_positive_integer(arg) {
                    out.push(CompiledUtility::single(build_ring(format!("{arg}px"))));
                }
            }
        }
    }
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

enum GradientStopArg {
    Color(String),
    Position(String),
}

fn resolve_gradient_stop_arg(
    theme: &ThemeLookup,
    arg: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<GradientStopArg> {
    if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg) {
        let inferred = data_type.as_deref().or_else(|| {
            (!arg.starts_with('('))
                .then(|| infer_data_type(&value, &["color", "length", "percentage"]))
                .flatten()
        });
        if matches!(inferred, Some("length" | "percentage")) {
            return modifier
                .is_none()
                .then_some(GradientStopArg::Position(value));
        }
        return apply_color_modifier(theme, &value, modifier).map(GradientStopArg::Color);
    }
    if let Some(color) = theme.color_expr_in(&["--background-color", "--color"], arg, modifier) {
        return Some(GradientStopArg::Color(color));
    }
    if modifier.is_none() {
        if let Some(pos) = theme.resolve_prefix("--gradient-color-stop-positions", arg) {
            return Some(GradientStopArg::Position(pos));
        }
        if arg.strip_suffix('%').is_some_and(is_positive_integer) {
            return Some(GradientStopArg::Position(arg.to_owned()));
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
    out: &mut Vec<CompiledUtility>,
) {
    // Leading（`l("leading", ["--leading", "--spacing"], ..., { staticValues: { none } })`）
    if !negative
        && modifier.is_none()
        && let Some(arg) = strip_utility_prefix(full, "leading-")
    {
        let static_val = (arg == "px").then(|| "1px".to_owned());
        let mut vals = resolve_spacing_values_in(
            theme,
            arg,
            &["--leading", "--spacing"],
            false,
            false,
            static_val,
        );
        if vals.is_empty() && arg == "none" {
            vals.push("1".to_owned());
        }
        if !vals.is_empty() {
            let sort_nodes = (vals.len() > 1).then(|| {
                vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-leading", vals[0].clone()),
                    AstNode::decl("line-height", vals[0].clone()),
                ]
            });
            let mut nodes = Vec::with_capacity(1 + vals.len() * 2);
            nodes.push(AstNode::at_root(vec![]));
            for val in vals {
                nodes.push(AstNode::decl("--tw-leading", val.clone()));
                nodes.push(AstNode::decl("line-height", val));
            }
            out.push(CompiledUtility { nodes, sort_nodes });
        }
    }
    if modifier.is_none()
        && let Some(arg) = strip_utility_prefix(stem, "indent-")
    {
        let static_val = (arg == "px").then(|| if negative { "-1px" } else { "1px" }.to_owned());
        let vals = resolve_spacing_values_in(
            theme,
            arg,
            &["--text-indent", "--spacing"],
            negative,
            false,
            static_val,
        );
        if let Some(c) = single_prop_compiled("text-indent", vals) {
            out.push(c);
        }
    }

    // Background linear gradients（支持方向、角度、负角度与插值空间修饰符）
    if let Some(arg) = strip_utility_prefix(stem, "bg-linear-") {
        if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg) {
            if modifier.is_none() {
                let is_angle = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(&value, &["angle"]))
                    == Some("angle");
                if !negative || is_angle {
                    let final_val = if negative {
                        negate_css(&value, true)
                    } else {
                        value
                    };
                    out.push(CompiledUtility::single(vec![
                        AstNode::decl("--tw-gradient-position", final_val.clone()),
                        AstNode::decl(
                            "background-image",
                            format!("linear-gradient(var(--tw-gradient-stops,{final_val}))"),
                        ),
                    ]));
                }
            }
        } else if let Some(dir) = match arg {
            "to-t" if !negative => Some("to top".to_owned()),
            "to-tr" if !negative => Some("to top right".to_owned()),
            "to-r" if !negative => Some("to right".to_owned()),
            "to-br" if !negative => Some("to bottom right".to_owned()),
            "to-b" if !negative => Some("to bottom".to_owned()),
            "to-bl" if !negative => Some("to bottom left".to_owned()),
            "to-l" if !negative => Some("to left".to_owned()),
            "to-tl" if !negative => Some("to top left".to_owned()),
            _ if is_positive_integer(arg) => Some(if negative {
                format!("calc({arg}deg * -1)")
            } else {
                format!("{arg}deg")
            }),
            _ => None,
        } && let Some(interp) = resolve_gradient_interpolation_modifier(modifier)
        {
            out.push(CompiledUtility::single(vec![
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
            ]));
        }
    }
    if !negative {
        if let Some(arg) = strip_utility_prefix(stem, "from-")
            && let Some(stop) = resolve_gradient_stop_arg(theme, arg, modifier)
        {
            out.push(CompiledUtility::single(match stop {
                GradientStopArg::Color(color) => vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-sort", "--tw-gradient-from"),
                    AstNode::decl("--tw-gradient-from", color),
                    AstNode::decl(
                        "--tw-gradient-stops",
                        "var(--tw-gradient-via-stops, var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-to) var(--tw-gradient-to-position))",
                    ),
                ],
                GradientStopArg::Position(pos) => vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-gradient-from-position", pos),
                ],
            }));
        }
        if let Some(arg) = strip_utility_prefix(stem, "via-")
            && let Some(stop) = resolve_gradient_stop_arg(theme, arg, modifier)
        {
            out.push(CompiledUtility::single(match stop {
                GradientStopArg::Color(color) => vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-sort", "--tw-gradient-via"),
                    AstNode::decl("--tw-gradient-via", color),
                    AstNode::decl(
                        "--tw-gradient-via-stops",
                        "var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-via) var(--tw-gradient-via-position), var(--tw-gradient-to) var(--tw-gradient-to-position)",
                    ),
                    AstNode::decl("--tw-gradient-stops", "var(--tw-gradient-via-stops)"),
                ],
                GradientStopArg::Position(pos) => vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-gradient-via-position", pos),
                ],
            }));
        }
        if let Some(arg) = strip_utility_prefix(stem, "to-")
            && let Some(stop) = resolve_gradient_stop_arg(theme, arg, modifier)
        {
            out.push(CompiledUtility::single(match stop {
                GradientStopArg::Color(color) => vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-sort", "--tw-gradient-to"),
                    AstNode::decl("--tw-gradient-to", color),
                    AstNode::decl(
                        "--tw-gradient-stops",
                        "var(--tw-gradient-via-stops, var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-to) var(--tw-gradient-to-position))",
                    ),
                ],
                GradientStopArg::Position(pos) => vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-gradient-to-position", pos),
                ],
            }));
        }

        // Background color / image / blend
        if let Some(arg) = strip_utility_prefix(stem, "bg-blend-")
            && modifier.is_none()
            && is_background_blend_mode(arg)
        {
            out.push(CompiledUtility::single(vec![AstNode::decl(
                "background-blend-mode",
                arg,
            )]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "bg-") {
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                let inferred = data_type.as_deref().or_else(|| {
                    (!arg.starts_with('('))
                        .then(|| {
                            infer_data_type(
                                &value,
                                &[
                                    "image",
                                    "color",
                                    "percentage",
                                    "position",
                                    "bg-size",
                                    "length",
                                    "url",
                                ],
                            )
                        })
                        .flatten()
                });
                let nodes = match inferred {
                    Some("percentage" | "position") => modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-position", value)]),
                    Some("bg-size" | "length" | "size") => modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-size", value)]),
                    Some("image" | "url") => modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-image", value)]),
                    _ => theme
                        .resolve_color_value_in(&["--background-color", "--color"], arg, modifier)
                        .map(|color| vec![AstNode::decl("background-color", color)]),
                };
                if let Some(n) = nodes {
                    out.push(CompiledUtility::single(n));
                }
            } else if let Some(color) =
                theme.resolve_color_value_in(&["--background-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "background-color",
                    color,
                )]));
            } else if modifier.is_none()
                && let Some(img) = theme.resolve_prefix("--background-image", arg)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "background-image",
                    img,
                )]));
            }
        }

        // Text shadow / size / color
        if let Some(arg) = strip_utility_prefix(stem, "text-shadow-") {
            if arg == "none" {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("text-shadow", "none"),
                    ]));
                }
            } else if arg == "inherit" {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("--tw-text-shadow-color", arg),
                    ]));
                }
            } else if let Some(raw_shadow) = theme.get_prefix("--text-shadow", arg) {
                if let Some(alpha) = shadow_opacity_modifier(modifier) {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-text-shadow-alpha", pct.clone()));
                    }
                    push_shadow_decls(
                        &mut nodes,
                        "text-shadow",
                        raw_shadow,
                        "--tw-text-shadow-color",
                        alpha.as_deref(),
                        false,
                    );
                    out.push(CompiledUtility::single(nodes));
                }
            } else if let Some(CandidateValue::Arbitrary { value, data_type }) =
                parse_candidate_value(arg)
            {
                if is_arbitrary_shadow_color(arg, &value, data_type.as_deref()) {
                    if let Some(color) = theme.resolve_color_value_in(
                        &["--text-shadow-color", "--color"],
                        arg,
                        modifier,
                    ) {
                        out.push(CompiledUtility::single(vec![
                            AstNode::at_root(vec![]),
                            AstNode::decl(
                                "--tw-text-shadow-color",
                                format!(
                                    "color-mix(in oklab, {color} var(--tw-text-shadow-alpha), transparent)"
                                ),
                            ),
                        ]));
                    }
                } else if let Some(alpha) = shadow_opacity_modifier(modifier) {
                    let mut nodes = vec![AstNode::at_root(vec![])];
                    if let Some(ref pct) = alpha {
                        nodes.push(AstNode::decl("--tw-text-shadow-alpha", pct.clone()));
                    }
                    push_shadow_decls(
                        &mut nodes,
                        "text-shadow",
                        &value,
                        "--tw-text-shadow-color",
                        alpha.as_deref(),
                        false,
                    );
                    out.push(CompiledUtility::single(nodes));
                }
            } else if let Some(color) =
                theme.resolve_color_value_in(&["--text-shadow-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl(
                        "--tw-text-shadow-color",
                        format!(
                            "color-mix(in oklab, {color} var(--tw-text-shadow-alpha), transparent)"
                        ),
                    ),
                ]));
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "text-") {
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                let is_font_size = matches!(
                    data_type.as_deref().or_else(|| {
                        infer_data_type(
                            &value,
                            &[
                                "color",
                                "length",
                                "percentage",
                                "absolute-size",
                                "relative-size",
                            ],
                        )
                    }),
                    Some("size" | "length" | "percentage" | "absolute-size" | "relative-size")
                );
                if is_font_size {
                    let mut nodes = vec![AstNode::decl("font-size", value)];
                    if let Some(m) = modifier {
                        if let Some(lh) = resolve_text_line_height_modifier(theme, m) {
                            nodes.push(AstNode::decl("line-height", lh));
                            out.push(CompiledUtility::single(nodes));
                        }
                    } else {
                        out.push(CompiledUtility::single(nodes));
                    }
                } else if let Some(color) =
                    theme.resolve_color_value_in(&["--text-color", "--color"], arg, modifier)
                {
                    out.push(CompiledUtility::single(vec![AstNode::decl("color", color)]));
                }
            } else if let Some(color) =
                // 对齐 Tailwind 4.3.5 `text-*`：命名颜色（`--text-color`/`--color`）优先于字号（`--text-*`）。
                theme.color_expr_in(&["--text-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl("color", color)]));
            } else if let Some((key, size_val)) = theme.resolve_prefix_with_key("--text", arg) {
                let mut nodes = vec![AstNode::decl("font-size", size_val)];
                if let Some(m) = modifier {
                    if let Some(lh) = resolve_text_line_height_modifier(theme, m) {
                        nodes.push(AstNode::decl("line-height", lh));
                        out.push(CompiledUtility::single(nodes));
                    }
                } else {
                    if let Some(lh) = theme.resolve_var(&format!("{key}--line-height")) {
                        nodes.push(AstNode::decl(
                            "line-height",
                            format!("var(--tw-leading, {lh})"),
                        ));
                    }
                    if let Some(ls) = theme.resolve_var(&format!("{key}--letter-spacing")) {
                        nodes.push(AstNode::decl(
                            "letter-spacing",
                            format!("var(--tw-tracking, {ls})"),
                        ));
                    }
                    if let Some(fw) = theme.resolve_var(&format!("{key}--font-weight")) {
                        nodes.push(AstNode::decl(
                            "font-weight",
                            format!("var(--tw-font-weight, {fw})"),
                        ));
                    }
                    out.push(CompiledUtility::single(nodes));
                }
            }
        }

        // Font family / weight（拒绝任何 `/modifier`，先查 `--font` 再查 `--font-weight`，与 Tailwind 4.3.5 一致）
        if modifier.is_none()
            && let Some(arg) = strip_utility_prefix(stem, "font-")
        {
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                let inferred = data_type.as_deref().or_else(|| {
                    (!arg.starts_with('('))
                        .then(|| {
                            infer_data_type(&value, &["number", "generic-name", "family-name"])
                        })
                        .flatten()
                });
                let nodes = match inferred {
                    Some("generic-name" | "family-name") => {
                        vec![AstNode::decl("font-family", value)]
                    }
                    _ => vec![
                        AstNode::at_root(vec![]),
                        AstNode::decl("--tw-font-weight", value.clone()),
                        AstNode::decl("font-weight", value),
                    ],
                };
                out.push(CompiledUtility::single(nodes));
            } else if let Some((key, fam_val)) = theme.resolve_prefix_with_key("--font", arg) {
                let mut nodes = vec![AstNode::decl("font-family", fam_val)];
                if let Some(ffs) = theme.resolve_var(&format!("{key}--font-feature-settings")) {
                    nodes.push(AstNode::decl("font-feature-settings", ffs));
                }
                if let Some(fvs) = theme.resolve_var(&format!("{key}--font-variation-settings")) {
                    nodes.push(AstNode::decl("font-variation-settings", fvs));
                }
                out.push(CompiledUtility::single(nodes));
            } else if let Some(weight_val) = theme.resolve_prefix("--font-weight", arg) {
                out.push(CompiledUtility::single(vec![
                    AstNode::at_root(vec![]),
                    AstNode::decl("--tw-font-weight", weight_val.clone()),
                    AstNode::decl("font-weight", weight_val),
                ]));
            }
        }

        // Line-clamp / Decoration / Caret / Accent / Placeholder / Fill / Stroke
        if modifier.is_none()
            && let Some(arg) = strip_utility_prefix(full, "line-clamp-")
            && let Some(cv) = parse_candidate_value(arg)
        {
            match cv {
                CandidateValue::Named(n)
                    if n == "none" && !theme.has_prefix("--line-clamp", "none") =>
                {
                    out.push(CompiledUtility::single(vec![
                        AstNode::decl("overflow", "visible"),
                        AstNode::decl("display", "block"),
                        AstNode::decl("-webkit-box-orient", "horizontal"),
                        AstNode::decl("-webkit-line-clamp", "unset"),
                    ]));
                }
                other => {
                    let clamp_val = match other {
                        CandidateValue::Arbitrary { value, .. } => Some(value),
                        CandidateValue::Named(n) => {
                            if let Some(v) = theme.resolve_prefix("--line-clamp", &n) {
                                Some(v)
                            } else if is_positive_integer(&n) {
                                Some(n)
                            } else {
                                None
                            }
                        }
                    };
                    if let Some(v) = clamp_val {
                        out.push(CompiledUtility::single(vec![
                            AstNode::decl("overflow", "hidden"),
                            AstNode::decl("display", "-webkit-box"),
                            AstNode::decl("-webkit-box-orient", "vertical"),
                            AstNode::decl("-webkit-line-clamp", v),
                        ]));
                    }
                }
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "decoration-") {
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                if matches!(
                    data_type
                        .as_deref()
                        .or_else(|| infer_data_type(&value, &["color", "length", "percentage"])),
                    Some("length" | "percentage")
                ) {
                    if modifier.is_none() {
                        out.push(CompiledUtility::single(vec![AstNode::decl(
                            "text-decoration-thickness",
                            value,
                        )]));
                    }
                } else if let Some(color) = theme.resolve_color_value_in(
                    &["--text-decoration-color", "--color"],
                    arg,
                    modifier,
                ) {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "text-decoration-color",
                        color,
                    )]));
                }
            } else if let Some(thickness) = theme.resolve_prefix("--text-decoration-thickness", arg)
            {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "text-decoration-thickness",
                        thickness,
                    )]));
                }
            } else if is_positive_integer(arg) {
                if modifier.is_none() {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "text-decoration-thickness",
                        format!("{arg}px"),
                    )]));
                }
            } else if let Some(color) =
                theme.color_expr_in(&["--text-decoration-color", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "text-decoration-color",
                    color,
                )]));
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "caret-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--caret-color", "--color"], arg, modifier)
        {
            out.push(CompiledUtility::single(vec![AstNode::decl(
                "caret-color",
                color,
            )]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "accent-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--accent-color", "--color"], arg, modifier)
        {
            out.push(CompiledUtility::single(vec![AstNode::decl(
                "accent-color",
                color,
            )]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "placeholder-")
            && let Some(color) =
                theme.resolve_color_value_in(&["--placeholder-color", "--color"], arg, modifier)
        {
            out.push(CompiledUtility::single(vec![AstNode::rule(
                "&::placeholder",
                vec![
                    AstNode::decl("--tw-sort", "placeholder-color"),
                    AstNode::decl("color", color),
                ],
            )]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "fill-")
            && let Some(color) = theme.resolve_color_value_in(&["--fill", "--color"], arg, modifier)
        {
            out.push(CompiledUtility::single(vec![AstNode::decl("fill", color)]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "stroke-") {
            if let Some(CandidateValue::Arbitrary { value, data_type }) = parse_candidate_value(arg)
            {
                if matches!(
                    data_type.as_deref().or_else(|| {
                        infer_data_type(&value, &["color", "number", "length", "percentage"])
                    }),
                    Some("number" | "length" | "percentage")
                ) {
                    if modifier.is_none() {
                        out.push(CompiledUtility::single(vec![AstNode::decl(
                            "stroke-width",
                            value,
                        )]));
                    }
                } else if let Some(color) =
                    theme.resolve_color_value_in(&["--stroke", "--color"], arg, modifier)
                {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "stroke", color,
                    )]));
                }
            } else if let Some(color) = theme.color_expr_in(&["--stroke", "--color"], arg, modifier)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "stroke", color,
                )]));
            } else if modifier.is_none() {
                if let Some(width) = theme.resolve_prefix("--stroke-width", arg) {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "stroke-width",
                        width,
                    )]));
                } else if is_positive_integer(arg) {
                    out.push(CompiledUtility::single(vec![AstNode::decl(
                        "stroke-width",
                        arg,
                    )]));
                }
            }
        }
    }

    // Underline-offset（允许负值、主题覆写、auto 与任意值）
    if modifier.is_none()
        && let Some(arg) = strip_utility_prefix(stem, "underline-offset-")
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--text-underline-offset", &n) {
                    Some(negate_css(&v, negative))
                } else if is_positive_integer(&n) {
                    Some(if negative {
                        format!("calc({n}px * -1)")
                    } else {
                        format!("{n}px")
                    })
                } else if n == "auto" && !negative {
                    Some("auto".to_owned())
                } else {
                    None
                }
            }
        })
    {
        out.push(CompiledUtility::single(vec![AstNode::decl(
            "text-underline-offset",
            val,
        )]));
    }

    // Tracking (allow negative; tracking supports arbitrary values)
    if modifier.is_none()
        && let Some(arg) = strip_utility_prefix(stem, "tracking-")
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
            CandidateValue::Named(n) => theme
                .resolve_prefix("--tracking", &n)
                .map(|v| negate_css(&v, negative)),
        })
    {
        out.push(CompiledUtility::single(vec![
            AstNode::decl("--tw-tracking", val.clone()),
            AstNode::decl("letter-spacing", val),
        ]));
    }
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
