//! 间距、尺寸、定位、网格、弹性布局、列表与光标类 Tailwind 工具展开。

use crate::candidate::{CandidateModifier, CandidateValue, parse_candidate_value};
use crate::order::AstNode;

use super::{
    CompiledUtility, ThemeLookup, fraction_to_percent, infer, is_aspect_fraction,
    is_positive_integer, is_strict_positive_integer, is_valid_spacing_multiplier, negate_css,
    resolve_spacing_values_in, single_prop_compiled, strip_utility_prefix, theme_fn,
};

fn compile_space_axis(
    vals: Vec<String>,
    sort_key: &str,
    reverse_var: &str,
    start_prop: &str,
    end_prop: &str,
) -> Option<CompiledUtility> {
    if vals.is_empty() {
        return None;
    }
    let build_pair = |val: &str| {
        let zero = is_zero_space_value(val);
        let start_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * var({reverse_var}))")
        };
        let end_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * calc(1 - var({reverse_var})))")
        };
        (start_val, end_val)
    };
    let sort_nodes = (vals.len() > 1).then(|| {
        let (start_val, end_val) = build_pair(&vals[0]);
        vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", sort_key),
                    AstNode::decl(reverse_var, "0"),
                    AstNode::decl(start_prop, start_val),
                    AstNode::decl(end_prop, end_val),
                ],
            ),
        ]
    });
    let mut inner = Vec::with_capacity(2 + vals.len() * 2);
    inner.push(AstNode::decl("--tw-sort", sort_key));
    inner.push(AstNode::decl(reverse_var, "0"));
    for val in &vals {
        let (start_val, end_val) = build_pair(val);
        inner.push(AstNode::decl(start_prop, start_val));
        inner.push(AstNode::decl(end_prop, end_val));
    }
    Some(CompiledUtility {
        nodes: vec![
            AstNode::at_root(vec![]),
            AstNode::rule(":where(& > :not(:last-child))", inner),
        ],
        sort_nodes,
    })
}

pub(super) fn compile_spacing_utility(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    _stem: &str,
    modifier: Option<&CandidateModifier>,
    out: &mut Vec<CompiledUtility>,
) {
    if modifier.is_some() {
        return;
    }

    // Padding (non-negative)
    const PADDING_PREFIXES: &[(&str, &str)] = &[
        ("px-", "padding-inline"),
        ("py-", "padding-block"),
        ("ps-", "padding-inline-start"),
        ("pe-", "padding-inline-end"),
        ("pbs-", "padding-block-start"),
        ("pbe-", "padding-block-end"),
        ("pt-", "padding-top"),
        ("pr-", "padding-right"),
        ("pb-", "padding-bottom"),
        ("pl-", "padding-left"),
        ("p-", "padding"),
    ];
    if !negative {
        for &(prefix, prop) in PADDING_PREFIXES {
            if let Some(arg) = strip_utility_prefix(full, prefix) {
                let static_val = (arg == "px").then(|| "1px".to_owned());
                let vals = resolve_spacing_values_in(
                    theme,
                    arg,
                    &["--padding", "--spacing"],
                    false,
                    false,
                    static_val,
                );
                if let Some(c) = single_prop_compiled(prop, vals) {
                    out.push(c);
                }
            }
        }
    }

    // Margin (allows negative & auto)
    const MARGIN_PREFIXES: &[(&str, &str)] = &[
        ("mx-", "margin-inline"),
        ("my-", "margin-block"),
        ("ms-", "margin-inline-start"),
        ("me-", "margin-inline-end"),
        ("mbs-", "margin-block-start"),
        ("mbe-", "margin-block-end"),
        ("mt-", "margin-top"),
        ("mr-", "margin-right"),
        ("mb-", "margin-bottom"),
        ("ml-", "margin-left"),
        ("m-", "margin"),
    ];
    for &(prefix, prop) in MARGIN_PREFIXES {
        if let Some(arg) = strip_utility_prefix(full, prefix) {
            let static_val = match arg {
                "auto" if !negative => Some("auto".to_owned()),
                "px" => Some(if negative { "-1px" } else { "1px" }.to_owned()),
                _ => None,
            };
            let vals = resolve_spacing_values_in(
                theme,
                arg,
                &["--margin", "--spacing"],
                negative,
                false,
                static_val,
            );
            if let Some(c) = single_prop_compiled(prop, vals) {
                out.push(c);
            }
        }
    }

    // Gap（不早退，允许 `gap-x-*` 同时命中 `--gap-x-*` 覆写）
    if !negative {
        for &(prefix, prop) in &[
            ("gap-x-", "column-gap"),
            ("gap-y-", "row-gap"),
            ("gap-", "gap"),
        ] {
            if let Some(arg) = strip_utility_prefix(full, prefix) {
                let static_val = (arg == "px").then(|| "1px".to_owned());
                let vals = resolve_spacing_values_in(
                    theme,
                    arg,
                    &["--gap", "--spacing"],
                    false,
                    false,
                    static_val,
                );
                if let Some(c) = single_prop_compiled(prop, vals) {
                    out.push(c);
                }
            }
        }
    }

    // space-x / space-y (`--tw-sort: row-gap` / `column-gap`, 0 值按 Tailwind 4.3.5 展开为字面 `0`)
    if let Some(arg) = strip_utility_prefix(full, "space-x-") {
        let static_val = (arg == "px").then(|| if negative { "-1px" } else { "1px" }.to_owned());
        let vals = resolve_spacing_values_in(
            theme,
            arg,
            &["--space", "--spacing"],
            negative,
            false,
            static_val,
        );
        if let Some(c) = compile_space_axis(
            vals,
            "row-gap",
            "--tw-space-x-reverse",
            "margin-inline-start",
            "margin-inline-end",
        ) {
            out.push(c);
        }
    }
    if let Some(arg) = strip_utility_prefix(full, "space-y-") {
        let static_val = (arg == "px").then(|| if negative { "-1px" } else { "1px" }.to_owned());
        let vals = resolve_spacing_values_in(
            theme,
            arg,
            &["--space", "--spacing"],
            negative,
            false,
            static_val,
        );
        if let Some(c) = compile_space_axis(
            vals,
            "column-gap",
            "--tw-space-y-reverse",
            "margin-block-start",
            "margin-block-end",
        ) {
            out.push(c);
        }
    }

    // scroll-margin (allows negative)
    const SCROLL_MARGIN_PREFIXES: &[(&str, &str)] = &[
        ("scroll-mbs-", "scroll-margin-block-start"),
        ("scroll-mbe-", "scroll-margin-block-end"),
        ("scroll-mx-", "scroll-margin-inline"),
        ("scroll-my-", "scroll-margin-block"),
        ("scroll-ms-", "scroll-margin-inline-start"),
        ("scroll-me-", "scroll-margin-inline-end"),
        ("scroll-mt-", "scroll-margin-top"),
        ("scroll-mr-", "scroll-margin-right"),
        ("scroll-mb-", "scroll-margin-bottom"),
        ("scroll-ml-", "scroll-margin-left"),
        ("scroll-m-", "scroll-margin"),
    ];
    for &(prefix, prop) in SCROLL_MARGIN_PREFIXES {
        if let Some(arg) = strip_utility_prefix(full, prefix) {
            let static_val =
                (arg == "px").then(|| if negative { "-1px" } else { "1px" }.to_owned());
            let vals = resolve_spacing_values_in(
                theme,
                arg,
                &["--scroll-margin", "--spacing"],
                negative,
                false,
                static_val,
            );
            if let Some(c) = single_prop_compiled(prop, vals) {
                out.push(c);
            }
        }
    }

    // scroll-padding (non-negative only, matching Tailwind 4.3.5 `utilities.ts`)
    const SCROLL_PADDING_PREFIXES: &[(&str, &str)] = &[
        ("scroll-pbs-", "scroll-padding-block-start"),
        ("scroll-pbe-", "scroll-padding-block-end"),
        ("scroll-px-", "scroll-padding-inline"),
        ("scroll-py-", "scroll-padding-block"),
        ("scroll-ps-", "scroll-padding-inline-start"),
        ("scroll-pe-", "scroll-padding-inline-end"),
        ("scroll-pt-", "scroll-padding-top"),
        ("scroll-pr-", "scroll-padding-right"),
        ("scroll-pb-", "scroll-padding-bottom"),
        ("scroll-pl-", "scroll-padding-left"),
        ("scroll-p-", "scroll-padding"),
    ];
    if !negative {
        for &(prefix, prop) in SCROLL_PADDING_PREFIXES {
            if let Some(arg) = strip_utility_prefix(full, prefix) {
                let static_val = (arg == "px").then(|| "1px".to_owned());
                let vals = resolve_spacing_values_in(
                    theme,
                    arg,
                    &["--scroll-padding", "--spacing"],
                    false,
                    false,
                    static_val,
                );
                if let Some(c) = single_prop_compiled(prop, vals) {
                    out.push(c);
                }
            }
        }
    }
}

/// 对应 Tailwind 4.3.5 `space-x` / `space-y` 零折叠规则：
/// 在主题函数展开前直接检查已解析的值本身（仅 `--spacing(0)`、`--spacing(-0)`、无单位 `0` 或零 `<length>` 折叠为 `0`，
/// 不折叠 `0%` 或 `-space-x-[0px]` 产出的 `calc(0px * -1)`）。
fn is_zero_space_value(val: &str) -> bool {
    if val == "--spacing(0)" || val == "--spacing(-0)" {
        return true;
    }
    match theme_fn::parse_tailwind_dimension(val) {
        Some((num, None)) => num == 0.0,
        Some((num, Some(_))) => num == 0.0 && infer::is_length(val),
        None => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SizingAxis {
    Width,
    Height,
    Size,
    Basis,
}

fn static_sizing_keyword(
    arg: &str,
    axis: SizingAxis,
    allow_auto: bool,
    allow_none: bool,
) -> Option<&'static str> {
    match arg {
        "px" => Some("1px"),
        "full" => Some("100%"),
        "auto" if allow_auto => Some("auto"),
        _ if axis == SizingAxis::Basis => None,
        "svw" => Some("100svw"),
        "lvw" => Some("100lvw"),
        "dvw" => Some("100dvw"),
        "svh" => Some("100svh"),
        "lvh" => Some("100lvh"),
        "dvh" => Some("100dvh"),
        "min" => Some("min-content"),
        "max" => Some("max-content"),
        "fit" => Some("fit-content"),
        "lh" if axis == SizingAxis::Height => Some("1lh"),
        "screen" => match axis {
            SizingAxis::Width => Some("100vw"),
            SizingAxis::Height => Some("100vh"),
            SizingAxis::Size | SizingAxis::Basis => None,
        },
        "none" if allow_none => Some("none"),
        _ => None,
    }
}

fn resolve_sizing_values(
    theme: &ThemeLookup,
    arg: &str,
    namespaces: &[&str],
    axis: SizingAxis,
    allow_auto: bool,
    allow_none: bool,
) -> Vec<String> {
    let static_val = static_sizing_keyword(arg, axis, allow_auto, allow_none).map(str::to_owned);
    resolve_spacing_values_in(theme, arg, namespaces, false, true, static_val)
}

pub(super) fn compile_layout_and_sizing(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
    out: &mut Vec<CompiledUtility>,
) {
    // Sizing (`w-`, `h-`, `min-w-`, `max-w-`, `min-h-`, `max-h-`, `basis-`, `size-`)
    if !negative {
        if let Some(arg) = strip_utility_prefix(full, "size-") {
            let vals = resolve_sizing_values(
                theme,
                arg,
                &["--size", "--spacing"],
                SizingAxis::Size,
                true,
                false,
            );
            if !vals.is_empty() {
                let sort_nodes = (vals.len() > 1).then(|| {
                    vec![
                        AstNode::decl("--tw-sort", "size"),
                        AstNode::decl("width", vals[0].clone()),
                        AstNode::decl("height", vals[0].clone()),
                    ]
                });
                let mut nodes = Vec::with_capacity(1 + vals.len() * 2);
                nodes.push(AstNode::decl("--tw-sort", "size"));
                for val in vals {
                    nodes.push(AstNode::decl("width", val.clone()));
                    nodes.push(AstNode::decl("height", val));
                }
                out.push(CompiledUtility { nodes, sort_nodes });
            }
        }
        for &(prefix, prop, namespaces, axis, allow_auto, allow_none) in &[
            (
                "min-w-",
                "min-width",
                &["--min-width", "--spacing", "--container"][..],
                SizingAxis::Width,
                true,
                false,
            ),
            (
                "max-w-",
                "max-width",
                &["--max-width", "--spacing", "--container"][..],
                SizingAxis::Width,
                false,
                true,
            ),
            (
                "min-h-",
                "min-height",
                &["--min-height", "--height", "--spacing"][..],
                SizingAxis::Height,
                true,
                false,
            ),
            (
                "max-h-",
                "max-height",
                &["--max-height", "--height", "--spacing"][..],
                SizingAxis::Height,
                false,
                true,
            ),
            (
                "w-",
                "width",
                &["--width", "--spacing", "--container"][..],
                SizingAxis::Width,
                true,
                false,
            ),
            (
                "h-",
                "height",
                &["--height", "--spacing"][..],
                SizingAxis::Height,
                true,
                false,
            ),
            (
                "basis-",
                "flex-basis",
                &["--flex-basis", "--spacing", "--container"][..],
                SizingAxis::Basis,
                true,
                false,
            ),
        ] {
            if let Some(arg) = strip_utility_prefix(full, prefix) {
                let vals =
                    resolve_sizing_values(theme, arg, namespaces, axis, allow_auto, allow_none);
                if let Some(c) = single_prop_compiled(prop, vals) {
                    out.push(c);
                }
            }
        }
    }

    // Inset / Top / Right / Bottom / Left / Logical Inset（不早退，允许 `inset-x-*` 同时命中 `--inset-x-*`）
    const INSET_PREFIXES: &[(&str, &str)] = &[
        ("inset-bs-", "inset-block-start"),
        ("inset-be-", "inset-block-end"),
        ("inset-x-", "inset-inline"),
        ("inset-y-", "inset-block"),
        ("inset-s-", "inset-inline-start"),
        ("inset-e-", "inset-inline-end"),
        ("inset-", "inset"),
        ("start-", "inset-inline-start"),
        ("end-", "inset-inline-end"),
        ("top-", "top"),
        ("right-", "right"),
        ("bottom-", "bottom"),
        ("left-", "left"),
    ];
    for &(prefix, prop) in INSET_PREFIXES {
        if let Some(arg) = strip_utility_prefix(full, prefix) {
            if matches!(arg, "0" | "1")
                && matches!(prefix, "start-" | "end-")
                && !theme.has_prefix("--inset", arg)
                && !theme.has_prefix("--spacing", arg)
                && theme.vars.contains_key("--spacing")
            {
                let val = if negative {
                    format!("calc(var(--spacing) * -{arg})")
                } else {
                    format!("calc(var(--spacing) * {arg})")
                };
                out.push(CompiledUtility::single(vec![AstNode::decl(prop, val)]));
                continue;
            }
            let static_val = match arg {
                "auto" if !negative => Some("auto".to_owned()),
                "full" => Some(if negative { "-100%" } else { "100%" }.to_owned()),
                "px" => Some(if negative { "-1px" } else { "1px" }.to_owned()),
                _ => None,
            };
            let vals = resolve_spacing_values_in(
                theme,
                arg,
                &["--inset", "--spacing"],
                negative,
                true,
                static_val,
            );
            if let Some(c) = single_prop_compiled(prop, vals) {
                out.push(c);
            }
        }
    }

    // Container queries (`@container`, `@container/<name>`, `@container-normal`, `@container-size`, `@container-[...]`)
    if !negative {
        let ctype = match stem {
            "@container" => Some("inline-size".to_owned()),
            "@container-normal" => Some("normal".to_owned()),
            "@container-size" => Some("size".to_owned()),
            _ => strip_utility_prefix(stem, "@container-")
                .and_then(parse_candidate_value)
                .and_then(|v| match v {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(_) => None,
                }),
        };
        if let Some(ctype) = ctype {
            let mut nodes = vec![AstNode::decl("container-type", ctype)];
            if let Some(m) = modifier {
                nodes.push(AstNode::decl("container-name", m.value.clone()));
            }
            out.push(CompiledUtility::single(nodes));
        }

        if let Some(arg) = strip_utility_prefix(full, "aspect-") {
            let is_arbitrary_syntax = arg.starts_with('[') || arg.starts_with('(');
            let val = if !is_arbitrary_syntax && let Some(v) = theme.resolve_prefix("--aspect", arg)
            {
                Some(v)
            } else if is_aspect_fraction(arg) {
                Some(arg.to_owned())
            } else {
                parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => match n.as_str() {
                        "square" => Some("1 / 1".to_owned()),
                        "auto" => Some("auto".to_owned()),
                        _ => None,
                    },
                })
            };
            if let Some(v) = val {
                out.push(CompiledUtility::single(vec![AstNode::decl(
                    "aspect-ratio",
                    v,
                )]));
            }
        }
    }

    // z-index & order
    if modifier.is_none()
        && let Some(arg) = strip_utility_prefix(full, "z-")
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--z-index", &n) {
                    Some(negate_css(&v, negative))
                } else if n == "auto" && !negative {
                    Some("auto".to_owned())
                } else if is_positive_integer(&n) {
                    Some(if negative { format!("-{n}") } else { n })
                } else {
                    None
                }
            }
        })
    {
        out.push(CompiledUtility::single(vec![AstNode::decl("z-index", val)]));
    }
    if modifier.is_none()
        && let Some(arg) = strip_utility_prefix(full, "order-")
        && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
            CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--order", &n) {
                    Some(negate_css(&v, negative))
                } else if is_positive_integer(&n) {
                    Some(if negative { format!("-{n}") } else { n })
                } else if !negative {
                    match n.as_str() {
                        "first" => Some("-9999".to_owned()),
                        "last" => Some("9999".to_owned()),
                        _ => None,
                    }
                } else {
                    None
                }
            }
        })
    {
        out.push(CompiledUtility::single(vec![AstNode::decl("order", val)]));
    }

    // Grid spans / start-end / placement（不早退，允许 `col-span-*`/`row-span-*` 同时命中 `--grid-column`/`--grid-row`）
    if modifier.is_none() {
        for &(prefix, prop) in &[("col-span-", "grid-column"), ("row-span-", "grid-row")] {
            if !negative && let Some(arg) = strip_utility_prefix(full, prefix) {
                let val = if arg == "full" {
                    Some("1 / -1".to_owned())
                } else if is_positive_integer(arg) {
                    Some(format!("span {arg} / span {arg}"))
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    Some(format!("span {value} / span {value}"))
                } else {
                    None
                };
                if let Some(v) = val {
                    out.push(CompiledUtility::single(vec![AstNode::decl(prop, v)]));
                }
            }
        }
        for &(prefix, prop, theme_prefix) in &[
            ("col-start-", "grid-column-start", "--grid-column-start"),
            ("col-end-", "grid-column-end", "--grid-column-end"),
            ("row-start-", "grid-row-start", "--grid-row-start"),
            ("row-end-", "grid-row-end", "--grid-row-end"),
            ("col-", "grid-column", "--grid-column"),
            ("row-", "grid-row", "--grid-row"),
        ] {
            if let Some(arg) = strip_utility_prefix(stem, prefix)
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix(theme_prefix, &n) {
                            Some(negate_css(&v, negative))
                        } else if is_positive_integer(&n) {
                            Some(if negative { format!("-{n}") } else { n })
                        } else if n == "auto" && !negative {
                            Some("auto".to_owned())
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(prop, val)]));
            }
        }
    }

    // `flex-<fraction>` 含 `/`，`parse_candidate_utility` 会把它拆成 `stem` + `modifier`，因此按 `full` 匹配。
    if !negative && let Some(arg) = strip_utility_prefix(full, "flex-") {
        if let Some(pct) = fraction_to_percent(arg, false) {
            out.push(CompiledUtility::single(vec![AstNode::decl("flex", pct)]));
        } else if modifier.is_none() {
            if is_positive_integer(arg) {
                out.push(CompiledUtility::single(vec![AstNode::decl("flex", arg)]));
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                out.push(CompiledUtility::single(vec![AstNode::decl("flex", value)]));
            }
        }
    }

    if !negative && modifier.is_none() {
        for &(prefix, prop) in &[("grow-", "flex-grow"), ("shrink-", "flex-shrink")] {
            if let Some(arg) = strip_utility_prefix(stem, prefix) {
                if is_positive_integer(arg) {
                    out.push(CompiledUtility::single(vec![AstNode::decl(prop, arg)]));
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    out.push(CompiledUtility::single(vec![AstNode::decl(prop, value)]));
                }
            }
        }
        if let Some(arg) = strip_utility_prefix(stem, "object-")
            && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                CandidateValue::Arbitrary { value, .. } => Some(value),
                CandidateValue::Named(n) => {
                    theme.resolve_prefix("--object-position", &n).or_else(|| {
                        match n.as_str() {
                            "center" => Some("center"),
                            "top" => Some("top"),
                            "bottom" => Some("bottom"),
                            "left" => Some("left"),
                            "right" => Some("right"),
                            "top-left" => Some("left top"),
                            "top-right" => Some("right top"),
                            "bottom-left" => Some("left bottom"),
                            "bottom-right" => Some("right bottom"),
                            _ => None,
                        }
                        .map(str::to_owned)
                    })
                }
            })
        {
            out.push(CompiledUtility::single(vec![AstNode::decl(
                "object-position",
                val,
            )]));
        }
        for &(prefix, prop, theme_prefix) in &[
            (
                "grid-cols-",
                "grid-template-columns",
                "--grid-template-columns",
            ),
            ("grid-rows-", "grid-template-rows", "--grid-template-rows"),
        ] {
            if let Some(arg) = strip_utility_prefix(full, prefix)
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix(theme_prefix, &n) {
                            Some(v)
                        } else if is_strict_positive_integer(&n) {
                            Some(format!("repeat({n}, minmax(0, 1fr))"))
                        } else if matches!(n.as_str(), "none" | "subgrid") {
                            Some(n)
                        } else {
                            None
                        }
                    }
                })
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(prop, val)]));
            }
        }
        for &(prefix, prop, theme_prefix) in &[
            ("auto-cols-", "grid-auto-columns", "--grid-auto-columns"),
            ("auto-rows-", "grid-auto-rows", "--grid-auto-rows"),
        ] {
            if let Some(arg) = strip_utility_prefix(full, prefix)
                && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix(theme_prefix, &n) {
                            Some(v)
                        } else if theme.vars.contains_key("--spacing")
                            && is_valid_spacing_multiplier(&n)
                        {
                            Some(if n == "0" {
                                "0px".to_owned()
                            } else if n == "1" {
                                "var(--spacing)".to_owned()
                            } else {
                                format!("calc(var(--spacing) * {n})")
                            })
                        } else {
                            match n.as_str() {
                                "auto" => Some("auto".to_owned()),
                                "min" => Some("min-content".to_owned()),
                                "max" => Some("max-content".to_owned()),
                                "fr" => Some("minmax(0, 1fr)".to_owned()),
                                _ => None,
                            }
                        }
                    }
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                })
            {
                out.push(CompiledUtility::single(vec![AstNode::decl(prop, val)]));
            }
        }
        if let Some(arg) = strip_utility_prefix(full, "columns-")
            && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                CandidateValue::Arbitrary { value, .. } => Some(value),
                CandidateValue::Named(n) => {
                    if let Some(v) = theme.resolve_namespaces(&["--columns", "--container"], &n) {
                        Some(v)
                    } else if is_positive_integer(&n) || n == "auto" {
                        Some(n)
                    } else {
                        None
                    }
                }
            })
        {
            out.push(CompiledUtility::single(vec![AstNode::decl("columns", val)]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "list-image-")
            && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                CandidateValue::Arbitrary { value, .. } => Some(value),
                CandidateValue::Named(n) => theme
                    .resolve_prefix("--list-style-image", &n)
                    .or_else(|| (n == "none").then(|| "none".to_owned())),
            })
        {
            out.push(CompiledUtility::single(vec![AstNode::decl(
                "list-style-image",
                val,
            )]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "list-")
            && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                CandidateValue::Arbitrary { value, .. } => Some(value),
                CandidateValue::Named(n) => {
                    if let Some(v) = theme.resolve_prefix("--list-style-type", &n) {
                        Some(v)
                    } else if matches!(n.as_str(), "none" | "disc" | "decimal") {
                        Some(n)
                    } else {
                        None
                    }
                }
            })
        {
            out.push(CompiledUtility::single(vec![AstNode::decl(
                "list-style-type",
                val,
            )]));
        }
        if let Some(arg) = strip_utility_prefix(stem, "cursor-")
            && let Some(val) = parse_candidate_value(arg).and_then(|cv| match cv {
                CandidateValue::Arbitrary { value, .. } => Some(value),
                CandidateValue::Named(n) => theme.resolve_prefix("--cursor", &n),
            })
        {
            out.push(CompiledUtility::single(vec![AstNode::decl("cursor", val)]));
        }
    }
}
