//! 间距、尺寸、定位、逻辑尺寸、网格、弹性、滚动、光标、列表与容器功能工具注册。

use crate::candidate::split_top_level;
use crate::order::AstNode;
use crate::properties::at_root_properties;

use super::infer::is_length;
use super::registry::{DefaultPolicy, FunctionalValue, ThemeFunctionalSpec, UtilityRegistry};
use super::theme_fn::parse_tailwind_dimension;
use super::{ThemeLookup, is_positive_int, is_strict_positive_int, is_valid_spacing_multiplier};

const WHERE_NOT_LAST_CHILD: &str = ":where(& > :not(:last-child))";

fn bare_positive_int(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_positive_int(value).then(|| value.to_owned())
}

fn bare_spacing_fn(theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    if theme.resolve_var("--spacing").is_none() || !is_valid_spacing_multiplier(value) {
        return None;
    }
    Some(format!("--spacing({value})"))
}

fn bare_grid_repeat(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_strict_positive_int(value).then(|| format!("repeat({value}, minmax(0, 1fr))"))
}

fn bare_aspect_fraction(
    _theme: &ThemeLookup,
    _value: &str,
    fraction: Option<&str>,
) -> Option<String> {
    let frac = fraction?;
    let parts = split_top_level(frac, '/');
    if parts.len() == 2
        && is_valid_spacing_multiplier(parts[0])
        && is_valid_spacing_multiplier(parts[1])
    {
        Some(frac.to_owned())
    } else {
        None
    }
}

fn static_single(
    prop: &'static str,
    expected: &'static str,
    css: &'static str,
    val: &str,
) -> Option<Vec<AstNode>> {
    (val == expected).then(|| vec![AstNode::decl(prop, css)])
}

fn static_origin(prop: &'static str, val: &str) -> Option<Vec<AstNode>> {
    let css = match val {
        "center" => "center",
        "top" => "top",
        "top-right" => "100% 0",
        "right" => "100%",
        "bottom-right" => "100% 100%",
        "bottom" => "bottom",
        "bottom-left" => "0 100%",
        "left" => "0",
        "top-left" => "0 0",
        _ => return None,
    };
    Some(vec![AstNode::decl(prop, css)])
}

fn static_auto_track(prop: &'static str, val: &str) -> Option<Vec<AstNode>> {
    let css = match val {
        "auto" => "auto",
        "min" => "min-content",
        "max" => "max-content",
        "fr" => "minmax(0, 1fr)",
        _ => return None,
    };
    Some(vec![AstNode::decl(prop, css)])
}

fn static_grid_template(prop: &'static str, val: &str) -> Option<Vec<AstNode>> {
    let css = match val {
        "none" => "none",
        "subgrid" => "subgrid",
        _ => return None,
    };
    Some(vec![AstNode::decl(prop, css)])
}

fn is_space_zero_value(val: &str) -> bool {
    if val == "--spacing(0)" || val == "--spacing(-0)" {
        return true;
    }
    let Some((num, unit)) = parse_tailwind_dimension(val) else {
        return false;
    };
    num == 0.0 && (unit.is_none() || is_length(val))
}

fn compile_space_axis(
    val: String,
    reverse_prop: &'static str,
    sort_prop: &'static str,
    start_prop: &'static str,
    end_prop: &'static str,
) -> Vec<AstNode> {
    let is_zero = is_space_zero_value(&val);
    let start_val = if is_zero {
        "0".to_owned()
    } else {
        format!("calc({val} * var({reverse_prop}))")
    };
    let end_val = if is_zero {
        "0".to_owned()
    } else {
        format!("calc({val} * calc(1 - var({reverse_prop})))")
    };
    vec![
        at_root_properties(&[reverse_prop]),
        AstNode::Rule {
            selector: WHERE_NOT_LAST_CHILD.to_owned(),
            nodes: vec![
                AstNode::decl("--tw-sort", sort_prop),
                AstNode::decl(reverse_prop, "0"),
                AstNode::decl(start_prop, start_val),
                AstNode::decl(end_prop, end_val),
            ],
        },
    ]
}

pub(super) fn register_spacing_layout(reg: &mut UtilityRegistry) {
    // 1. 定位 inset* / top / right / bottom / left
    for (root, prop) in [
        ("inset", "inset"),
        ("inset-x", "inset-inline"),
        ("inset-y", "inset-block"),
        ("inset-s", "inset-inline-start"),
        ("inset-e", "inset-inline-end"),
        ("inset-bs", "inset-block-start"),
        ("inset-be", "inset-block-end"),
        ("top", "top"),
        ("right", "right"),
        ("bottom", "bottom"),
        ("left", "left"),
    ] {
        reg.spacing(
            root,
            &["--inset", "--spacing"],
            true,
            true,
            None,
            move |v| vec![AstNode::decl(prop, v)],
        );
    }

    // legacy compat: start / end（直接 calc(spacing * n)，不走 --spacing() 折叠）
    for (root, prop) in [("start", "inset-inline-start"), ("end", "inset-inline-end")] {
        reg.functional_signed(root, move |theme, arg, negative| {
            let val = arg.value.as_ref()?;
            match val {
                FunctionalValue::Arbitrary { value, .. } => {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    let css = if negative {
                        format!("calc({value} * -1)")
                    } else {
                        value.clone()
                    };
                    Some(vec![AstNode::decl(prop, css)])
                }
                FunctionalValue::Named { value, fraction } => {
                    let lookup = fraction.as_deref().unwrap_or(value.as_str());
                    let mut resolved = theme.resolve_namespaces(&["--inset", "--spacing"], lookup);
                    if resolved.is_none()
                        && let Some(frac) = fraction.as_deref()
                    {
                        let parts = split_top_level(frac, '/');
                        if parts.len() != 2
                            || !is_positive_int(parts[0])
                            || !is_positive_int(parts[1])
                        {
                            return None;
                        }
                        resolved = Some(format!("calc({frac} * 100%)"));
                    }
                    if resolved.is_none()
                        && negative
                        && let Some(sp) = theme.resolve_var("--spacing")
                        && is_valid_spacing_multiplier(value)
                    {
                        return Some(vec![AstNode::decl(prop, format!("calc({sp} * -{value})"))]);
                    }
                    if resolved.is_none()
                        && let Some(sp) = theme.resolve_var("--spacing")
                        && is_valid_spacing_multiplier(value)
                    {
                        resolved = Some(format!("calc({sp} * {value})"));
                    }
                    let css = resolved?;
                    let final_css = if negative {
                        format!("calc({css} * -1)")
                    } else {
                        css
                    };
                    Some(vec![AstNode::decl(prop, final_css)])
                }
            }
        });
    }

    // 2. z-index / order / grid placement
    reg.theme_functional(
        "z",
        ThemeFunctionalSpec {
            theme_keys: &["--z-index"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_positive_int),
            handle_negative_bare: None,
            static_values: Some(|_, v| static_single("z-index", "auto", "auto", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("z-index", v)])),
        },
    );
    reg.theme_functional(
        "order",
        ThemeFunctionalSpec {
            theme_keys: &["--order"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_positive_int),
            handle_negative_bare: None,
            static_values: Some(|_, v| match v {
                "first" => Some(vec![AstNode::decl("order", "-9999")]),
                "last" => Some(vec![AstNode::decl("order", "9999")]),
                _ => None,
            }),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("order", v)])),
        },
    );
    for (root, key, prop) in [
        ("col", "--grid-column", "grid-column"),
        ("col-start", "--grid-column-start", "grid-column-start"),
        ("col-end", "--grid-column-end", "grid-column-end"),
        ("row", "--grid-row", "grid-row"),
        ("row-start", "--grid-row-start", "grid-row-start"),
        ("row-end", "--grid-row-end", "grid-row-end"),
    ] {
        let keys: &'static [&'static str] = match key {
            "--grid-column" => &["--grid-column"],
            "--grid-column-start" => &["--grid-column-start"],
            "--grid-column-end" => &["--grid-column-end"],
            "--grid-row" => &["--grid-row"],
            "--grid-row-start" => &["--grid-row-start"],
            _ => &["--grid-row-end"],
        };
        let static_fn: fn(&ThemeLookup, &str) -> Option<Vec<AstNode>> = match prop {
            "grid-column" => |_, v| static_single("grid-column", "auto", "auto", v),
            "grid-column-start" => |_, v| static_single("grid-column-start", "auto", "auto", v),
            "grid-column-end" => |_, v| static_single("grid-column-end", "auto", "auto", v),
            "grid-row" => |_, v| static_single("grid-row", "auto", "auto", v),
            "grid-row-start" => |_, v| static_single("grid-row-start", "auto", "auto", v),
            _ => |_, v| static_single("grid-row-end", "auto", "auto", v),
        };
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: keys,
                supports_negative: true,
                supports_fractions: false,
                default_value: DefaultPolicy::FromTheme,
                handle_bare: Some(bare_positive_int),
                handle_negative_bare: None,
                static_values: Some(static_fn),
                handle: Box::new(move |_, v, _| Some(vec![AstNode::decl(prop, v)])),
            },
        );
    }
    for (root, prop, static_fn) in [
        (
            "col-span",
            "grid-column",
            (|_, v| static_single("grid-column", "full", "1 / -1", v))
                as fn(&ThemeLookup, &str) -> Option<Vec<AstNode>>,
        ),
        (
            "row-span",
            "grid-row",
            (|_, v| static_single("grid-row", "full", "1 / -1", v))
                as fn(&ThemeLookup, &str) -> Option<Vec<AstNode>>,
        ),
    ] {
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: &[],
                supports_negative: false,
                supports_fractions: false,
                default_value: DefaultPolicy::FromTheme,
                handle_bare: Some(bare_positive_int),
                handle_negative_bare: None,
                static_values: Some(static_fn),
                handle: Box::new(move |_, v, _| {
                    Some(vec![AstNode::decl(prop, format!("span {v} / span {v}"))])
                }),
            },
        );
    }

    // 3. 外边距 m* / 内边距 p* / 缩进 indent / 滚动边距 scroll-m* / scroll-p*
    for (root, prop) in [
        ("m", "margin"),
        ("mx", "margin-inline"),
        ("my", "margin-block"),
        ("ms", "margin-inline-start"),
        ("me", "margin-inline-end"),
        ("mbs", "margin-block-start"),
        ("mbe", "margin-block-end"),
        ("mt", "margin-top"),
        ("mr", "margin-right"),
        ("mb", "margin-bottom"),
        ("ml", "margin-left"),
    ] {
        reg.spacing(
            root,
            &["--margin", "--spacing"],
            true,
            false,
            None,
            move |v| vec![AstNode::decl(prop, v)],
        );
    }
    for (root, prop) in [
        ("p", "padding"),
        ("px", "padding-inline"),
        ("py", "padding-block"),
        ("ps", "padding-inline-start"),
        ("pe", "padding-inline-end"),
        ("pbs", "padding-block-start"),
        ("pbe", "padding-block-end"),
        ("pt", "padding-top"),
        ("pr", "padding-right"),
        ("pb", "padding-bottom"),
        ("pl", "padding-left"),
    ] {
        reg.spacing(
            root,
            &["--padding", "--spacing"],
            false,
            false,
            None,
            move |v| vec![AstNode::decl(prop, v)],
        );
    }
    reg.spacing(
        "indent",
        &["--text-indent", "--spacing"],
        true,
        false,
        None,
        |v| vec![AstNode::decl("text-indent", v)],
    );
    for (root, prop) in [
        ("scroll-m", "scroll-margin"),
        ("scroll-mx", "scroll-margin-inline"),
        ("scroll-my", "scroll-margin-block"),
        ("scroll-ms", "scroll-margin-inline-start"),
        ("scroll-me", "scroll-margin-inline-end"),
        ("scroll-mbs", "scroll-margin-block-start"),
        ("scroll-mbe", "scroll-margin-block-end"),
        ("scroll-mt", "scroll-margin-top"),
        ("scroll-mr", "scroll-margin-right"),
        ("scroll-mb", "scroll-margin-bottom"),
        ("scroll-ml", "scroll-margin-left"),
    ] {
        reg.spacing(
            root,
            &["--scroll-margin", "--spacing"],
            true,
            false,
            None,
            move |v| vec![AstNode::decl(prop, v)],
        );
    }
    for (root, prop) in [
        ("scroll-p", "scroll-padding"),
        ("scroll-px", "scroll-padding-inline"),
        ("scroll-py", "scroll-padding-block"),
        ("scroll-ps", "scroll-padding-inline-start"),
        ("scroll-pe", "scroll-padding-inline-end"),
        ("scroll-pbs", "scroll-padding-block-start"),
        ("scroll-pbe", "scroll-padding-block-end"),
        ("scroll-pt", "scroll-padding-top"),
        ("scroll-pr", "scroll-padding-right"),
        ("scroll-pb", "scroll-padding-bottom"),
        ("scroll-pl", "scroll-padding-left"),
    ] {
        reg.spacing(
            root,
            &["--scroll-padding", "--spacing"],
            false,
            false,
            None,
            move |v| vec![AstNode::decl(prop, v)],
        );
    }

    // 4. line-clamp / aspect / size / w* / h* / inline* / block* / max-w-screen
    reg.theme_functional(
        "line-clamp",
        ThemeFunctionalSpec {
            theme_keys: &["--line-clamp"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_positive_int),
            handle_negative_bare: None,
            static_values: Some(|_, v| {
                (v == "none").then(|| {
                    vec![
                        AstNode::decl("overflow", "visible"),
                        AstNode::decl("display", "block"),
                        AstNode::decl("-webkit-box-orient", "horizontal"),
                        AstNode::decl("-webkit-line-clamp", "unset"),
                    ]
                })
            }),
            handle: Box::new(|_, v, _| {
                Some(vec![
                    AstNode::decl("overflow", "hidden"),
                    AstNode::decl("display", "-webkit-box"),
                    AstNode::decl("-webkit-box-orient", "vertical"),
                    AstNode::decl("-webkit-line-clamp", v),
                ])
            }),
        },
    );
    reg.theme_functional(
        "aspect",
        ThemeFunctionalSpec {
            theme_keys: &["--aspect"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_aspect_fraction),
            handle_negative_bare: None,
            static_values: Some(|_, v| match v {
                "auto" => Some(vec![AstNode::decl("aspect-ratio", "auto")]),
                "square" => Some(vec![AstNode::decl("aspect-ratio", "1 / 1")]),
                _ => None,
            }),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("aspect-ratio", v)])),
        },
    );
    reg.spacing("size", &["--size", "--spacing"], false, true, None, |v| {
        vec![
            AstNode::decl("--tw-sort", "size"),
            AstNode::decl("width", v.clone()),
            AstNode::decl("height", v),
        ]
    });
    for (root, keys, prop) in [
        ("w", &["--width", "--spacing", "--container"][..], "width"),
        (
            "min-w",
            &["--min-width", "--spacing", "--container"][..],
            "min-width",
        ),
        (
            "max-w",
            &["--max-width", "--spacing", "--container"][..],
            "max-width",
        ),
        ("h", &["--height", "--spacing"][..], "height"),
        (
            "min-h",
            &["--min-height", "--height", "--spacing"][..],
            "min-height",
        ),
        (
            "max-h",
            &["--max-height", "--height", "--spacing"][..],
            "max-height",
        ),
        ("inline", &["--spacing", "--container"][..], "inline-size"),
        (
            "min-inline",
            &["--spacing", "--container"][..],
            "min-inline-size",
        ),
        (
            "max-inline",
            &["--spacing", "--container"][..],
            "max-inline-size",
        ),
        ("block", &["--spacing"][..], "block-size"),
        ("min-block", &["--spacing"][..], "min-block-size"),
        ("max-block", &["--spacing"][..], "max-block-size"),
    ] {
        reg.spacing(root, keys, false, true, None, move |v| {
            vec![AstNode::decl(prop, v)]
        });
    }
    reg.functional("max-w-screen", |theme, arg| {
        let FunctionalValue::Named { value, .. } = arg.value.as_ref()? else {
            return None;
        };
        let bp = theme.resolve_prefix("--breakpoint", value)?;
        Some(vec![AstNode::decl("max-width", bp)])
    });

    // 5. flex / shrink / grow / flex-shrink / flex-grow / basis
    reg.functional("flex", |_, arg| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, .. } => arg
                .modifier
                .is_none()
                .then(|| vec![AstNode::decl("flex", value.clone())]),
            FunctionalValue::Named { value, fraction } => {
                if let Some(frac) = fraction.as_deref() {
                    let parts = split_top_level(frac, '/');
                    if parts.len() == 2 && is_positive_int(parts[0]) && is_positive_int(parts[1]) {
                        return Some(vec![AstNode::decl("flex", format!("calc({frac} * 100%)"))]);
                    }
                    return None;
                }
                if is_positive_int(value) && arg.modifier.is_none() {
                    return Some(vec![AstNode::decl("flex", value.clone())]);
                }
                None
            }
        }
    });
    for (root, prop) in [("shrink", "flex-shrink"), ("grow", "flex-grow")] {
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: &[],
                supports_negative: false,
                supports_fractions: false,
                default_value: DefaultPolicy::Static("1"),
                handle_bare: Some(bare_positive_int),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(move |_, v, _| Some(vec![AstNode::decl(prop, v)])),
            },
        );
    }
    for (root, prop) in [("flex-shrink", "flex-shrink"), ("flex-grow", "flex-grow")] {
        reg.functional(root, move |_, arg| {
            if arg.modifier.is_some() {
                return None;
            }
            match arg.value.as_ref() {
                None => Some(vec![AstNode::decl(prop, "1")]),
                Some(FunctionalValue::Arbitrary { value, .. }) => {
                    Some(vec![AstNode::decl(prop, value.clone())])
                }
                Some(FunctionalValue::Named { value, .. }) if is_positive_int(value) => {
                    Some(vec![AstNode::decl(prop, value.clone())])
                }
                _ => None,
            }
        });
    }
    reg.spacing(
        "basis",
        &["--flex-basis", "--spacing", "--container"],
        false,
        true,
        None,
        |v| vec![AstNode::decl("flex-basis", v)],
    );

    // 6. border-spacing*
    let bs_at_root = || at_root_properties(&["--tw-border-spacing-x", "--tw-border-spacing-y"]);
    const BS_VALUE: &str = "var(--tw-border-spacing-x) var(--tw-border-spacing-y)";
    reg.spacing(
        "border-spacing",
        &["--border-spacing", "--spacing"],
        false,
        false,
        None,
        move |v| {
            vec![
                bs_at_root(),
                AstNode::decl("--tw-border-spacing-x", v.clone()),
                AstNode::decl("--tw-border-spacing-y", v),
                AstNode::decl("border-spacing", BS_VALUE),
            ]
        },
    );
    reg.spacing(
        "border-spacing-x",
        &["--border-spacing", "--spacing"],
        false,
        false,
        None,
        move |v| {
            vec![
                bs_at_root(),
                AstNode::decl("--tw-border-spacing-x", v),
                AstNode::decl("border-spacing", BS_VALUE),
            ]
        },
    );
    reg.spacing(
        "border-spacing-y",
        &["--border-spacing", "--spacing"],
        false,
        false,
        None,
        move |v| {
            vec![
                bs_at_root(),
                AstNode::decl("--tw-border-spacing-y", v),
                AstNode::decl("border-spacing", BS_VALUE),
            ]
        },
    );

    // 7. origin / perspective-origin / perspective / cursor / list / list-image / columns
    reg.theme_functional(
        "origin",
        ThemeFunctionalSpec {
            theme_keys: &["--transform-origin"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| static_origin("transform-origin", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("transform-origin", v)])),
        },
    );
    reg.theme_functional(
        "perspective-origin",
        ThemeFunctionalSpec {
            theme_keys: &["--perspective-origin"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| static_origin("perspective-origin", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("perspective-origin", v)])),
        },
    );
    reg.theme_functional(
        "perspective",
        ThemeFunctionalSpec {
            theme_keys: &["--perspective"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| static_single("perspective", "none", "none", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("perspective", v)])),
        },
    );
    reg.theme_functional(
        "cursor",
        ThemeFunctionalSpec::simple(&["--cursor"], |v| vec![AstNode::decl("cursor", v)]),
    );
    reg.theme_functional(
        "list",
        ThemeFunctionalSpec {
            theme_keys: &["--list-style-type"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| match v {
                "none" | "disc" | "decimal" => Some(vec![AstNode::decl("list-style-type", v)]),
                _ => None,
            }),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("list-style-type", v)])),
        },
    );
    reg.theme_functional(
        "list-image",
        ThemeFunctionalSpec {
            theme_keys: &["--list-style-image"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| static_single("list-style-image", "none", "none", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("list-style-image", v)])),
        },
    );
    reg.theme_functional(
        "columns",
        ThemeFunctionalSpec {
            theme_keys: &["--columns", "--container"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_positive_int),
            handle_negative_bare: None,
            static_values: Some(|_, v| static_single("columns", "auto", "auto", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("columns", v)])),
        },
    );

    // 8. auto-cols / auto-rows / grid-cols / grid-rows / gap* / space-x / space-y
    reg.theme_functional(
        "auto-cols",
        ThemeFunctionalSpec {
            theme_keys: &["--grid-auto-columns"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_spacing_fn),
            handle_negative_bare: None,
            static_values: Some(|_, v| static_auto_track("grid-auto-columns", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("grid-auto-columns", v)])),
        },
    );
    reg.theme_functional(
        "auto-rows",
        ThemeFunctionalSpec {
            theme_keys: &["--grid-auto-rows"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_spacing_fn),
            handle_negative_bare: None,
            static_values: Some(|_, v| static_auto_track("grid-auto-rows", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("grid-auto-rows", v)])),
        },
    );
    reg.theme_functional(
        "grid-cols",
        ThemeFunctionalSpec {
            theme_keys: &["--grid-template-columns"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_grid_repeat),
            handle_negative_bare: None,
            static_values: Some(|_, v| static_grid_template("grid-template-columns", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("grid-template-columns", v)])),
        },
    );
    reg.theme_functional(
        "grid-rows",
        ThemeFunctionalSpec {
            theme_keys: &["--grid-template-rows"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_grid_repeat),
            handle_negative_bare: None,
            static_values: Some(|_, v| static_grid_template("grid-template-rows", v)),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("grid-template-rows", v)])),
        },
    );
    for (root, prop) in [
        ("gap", "gap"),
        ("gap-x", "column-gap"),
        ("gap-y", "row-gap"),
    ] {
        reg.spacing(
            root,
            &["--gap", "--spacing"],
            false,
            false,
            None,
            move |v| vec![AstNode::decl(prop, v)],
        );
    }
    reg.spacing(
        "space-x",
        &["--space", "--spacing"],
        true,
        false,
        None,
        |v| {
            compile_space_axis(
                v,
                "--tw-space-x-reverse",
                "row-gap",
                "margin-inline-start",
                "margin-inline-end",
            )
        },
    );
    reg.spacing(
        "space-y",
        &["--space", "--spacing"],
        true,
        false,
        None,
        |v| {
            compile_space_axis(
                v,
                "--tw-space-y-reverse",
                "column-gap",
                "margin-block-start",
                "margin-block-end",
            )
        },
    );

    // 9. tab / object / align / @container
    reg.theme_functional(
        "tab",
        ThemeFunctionalSpec {
            theme_keys: &[],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_positive_int),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("tab-size", v)])),
        },
    );
    reg.theme_functional(
        "object",
        ThemeFunctionalSpec {
            theme_keys: &["--object-position"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| {
                let css = match v {
                    "top" => "top",
                    "top-left" => "left top",
                    "top-right" => "right top",
                    "bottom" => "bottom",
                    "bottom-left" => "left bottom",
                    "bottom-right" => "right bottom",
                    "left" => "left",
                    "right" => "right",
                    "center" => "center",
                    _ => return None,
                };
                Some(vec![AstNode::decl("object-position", css)])
            }),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("object-position", v)])),
        },
    );
    reg.theme_functional(
        "align",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("vertical-align", v)]),
    );
    reg.functional("@container", |_, arg| {
        let ct = match arg.value.as_ref() {
            None => "inline-size".to_owned(),
            Some(FunctionalValue::Arbitrary { value, .. }) => value.clone(),
            Some(FunctionalValue::Named { value, .. }) if value == "normal" => "normal".to_owned(),
            Some(FunctionalValue::Named { value, .. }) if value == "size" => "size".to_owned(),
            _ => return None,
        };
        let mut nodes = vec![AstNode::decl("container-type", ct)];
        if let Some(m) = arg.modifier {
            nodes.push(AstNode::decl("container-name", m.value.clone()));
        }
        Some(nodes)
    });
}
