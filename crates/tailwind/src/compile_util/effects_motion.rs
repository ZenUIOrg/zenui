//! 滤镜、背景滤镜、透明度、变换、过渡、动效与内容杂项功能工具注册。

use crate::order::AstNode;
use crate::properties::at_root_properties;

use super::infer::infer_data_type;
use super::registry::{DefaultPolicy, FunctionalValue, ThemeFunctionalSpec, UtilityRegistry};
use super::{ThemeLookup, is_positive_int, is_valid_spacing_multiplier};

pub(super) const FILTER_PROPS: &[&str] = &[
    "--tw-blur",
    "--tw-brightness",
    "--tw-contrast",
    "--tw-grayscale",
    "--tw-hue-rotate",
    "--tw-invert",
    "--tw-opacity",
    "--tw-saturate",
    "--tw-sepia",
    "--tw-drop-shadow",
    "--tw-drop-shadow-color",
    "--tw-drop-shadow-alpha",
    "--tw-drop-shadow-size",
];

const BACKDROP_PROPS: &[&str] = &[
    "--tw-backdrop-blur",
    "--tw-backdrop-brightness",
    "--tw-backdrop-contrast",
    "--tw-backdrop-grayscale",
    "--tw-backdrop-hue-rotate",
    "--tw-backdrop-invert",
    "--tw-backdrop-opacity",
    "--tw-backdrop-saturate",
    "--tw-backdrop-sepia",
];

pub(super) const FILTER_VALUE: &str = "var(--tw-blur, ) var(--tw-brightness, ) var(--tw-contrast, ) var(--tw-grayscale, ) var(--tw-hue-rotate, ) var(--tw-invert, ) var(--tw-saturate, ) var(--tw-sepia, ) var(--tw-drop-shadow, )";
const BACKDROP_VALUE: &str = "var(--tw-backdrop-blur, ) var(--tw-backdrop-brightness, ) var(--tw-backdrop-contrast, ) var(--tw-backdrop-grayscale, ) var(--tw-backdrop-hue-rotate, ) var(--tw-backdrop-invert, ) var(--tw-backdrop-opacity, ) var(--tw-backdrop-saturate, ) var(--tw-backdrop-sepia, )";

const TRANSLATE_PROPS: &[&str] = &["--tw-translate-x", "--tw-translate-y", "--tw-translate-z"];
const SCALE_PROPS: &[&str] = &["--tw-scale-x", "--tw-scale-y", "--tw-scale-z"];
const TRANSFORM_PROPS: &[&str] = &[
    "--tw-rotate-x",
    "--tw-rotate-y",
    "--tw-rotate-z",
    "--tw-skew-x",
    "--tw-skew-y",
];
const TRANSFORM_VALUE: &str = "var(--tw-rotate-x, ) var(--tw-rotate-y, ) var(--tw-rotate-z, ) var(--tw-skew-x, ) var(--tw-skew-y, )";

const TRANSITION_DEFAULT: &str = "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, --tw-gradient-from, --tw-gradient-via, --tw-gradient-to, opacity, box-shadow, transform, translate, scale, rotate, filter, -webkit-backdrop-filter, backdrop-filter, display, content-visibility, overlay, pointer-events";
const TRANSITION_COLORS: &str = "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, --tw-gradient-from, --tw-gradient-via, --tw-gradient-to";

fn bare_pct(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_positive_int(value).then(|| format!("{value}%"))
}

fn bare_opacity_pct(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_valid_spacing_multiplier(value).then(|| format!("{value}%"))
}

fn bare_deg(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_positive_int(value).then(|| format!("{value}deg"))
}

fn bare_ms(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_positive_int(value).then(|| format!("{value}ms"))
}

fn filter_decls(slot: &'static str, expr: String) -> Vec<AstNode> {
    vec![
        at_root_properties(FILTER_PROPS),
        AstNode::decl(slot, expr),
        AstNode::decl("filter", FILTER_VALUE),
    ]
}

fn backdrop_decls(slot: &'static str, expr: String) -> Vec<AstNode> {
    vec![
        at_root_properties(BACKDROP_PROPS),
        AstNode::decl(slot, expr),
        AstNode::decl("-webkit-backdrop-filter", BACKDROP_VALUE),
        AstNode::decl("backdrop-filter", BACKDROP_VALUE),
    ]
}

fn transition_timing_and_duration(theme: &ThemeLookup) -> (String, String) {
    let tf = theme
        .resolve_var("--default-transition-timing-function")
        .unwrap_or_else(|| "ease".to_owned());
    let dur = theme
        .resolve_var("--default-transition-duration")
        .unwrap_or_else(|| "0s".to_owned());
    (
        format!("var(--tw-ease, {tf})"),
        format!("var(--tw-duration, {dur})"),
    )
}

pub(super) fn register_effects_motion(reg: &mut UtilityRegistry) {
    // 2. 滤镜与背景滤镜 + opacity
    reg.functional("filter", |_, arg| {
        if arg.modifier.is_some() {
            return None;
        }
        match arg.value.as_ref() {
            None => Some(vec![
                at_root_properties(FILTER_PROPS),
                AstNode::decl("filter", FILTER_VALUE),
            ]),
            Some(FunctionalValue::Arbitrary { value, .. }) => {
                Some(vec![AstNode::decl("filter", value.clone())])
            }
            Some(FunctionalValue::Named { value, .. }) if value == "none" => {
                Some(vec![AstNode::decl("filter", "none")])
            }
            _ => None,
        }
    });
    reg.functional("backdrop-filter", |_, arg| {
        if arg.modifier.is_some() {
            return None;
        }
        match arg.value.as_ref() {
            None => Some(vec![
                at_root_properties(BACKDROP_PROPS),
                AstNode::decl("-webkit-backdrop-filter", BACKDROP_VALUE),
                AstNode::decl("backdrop-filter", BACKDROP_VALUE),
            ]),
            Some(FunctionalValue::Arbitrary { value, .. }) => Some(vec![
                AstNode::decl("-webkit-backdrop-filter", value.clone()),
                AstNode::decl("backdrop-filter", value.clone()),
            ]),
            Some(FunctionalValue::Named { value, .. }) if value == "none" => Some(vec![
                AstNode::decl("-webkit-backdrop-filter", "none"),
                AstNode::decl("backdrop-filter", "none"),
            ]),
            _ => None,
        }
    });

    reg.theme_functional(
        "blur",
        ThemeFunctionalSpec {
            theme_keys: &["--blur"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| {
                (v == "none").then(|| filter_decls("--tw-blur", " ".to_owned()))
            }),
            handle: Box::new(|_, v, _| Some(filter_decls("--tw-blur", format!("blur({v})")))),
        },
    );
    reg.theme_functional(
        "backdrop-blur",
        ThemeFunctionalSpec {
            theme_keys: &["--backdrop-blur", "--blur"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| {
                (v == "none").then(|| backdrop_decls("--tw-backdrop-blur", " ".to_owned()))
            }),
            handle: Box::new(|_, v, _| {
                Some(backdrop_decls("--tw-backdrop-blur", format!("blur({v})")))
            }),
        },
    );

    for (root, keys, slot, css_fn, default_policy) in [
        (
            "brightness",
            &["--brightness"][..],
            "--tw-brightness",
            "brightness",
            DefaultPolicy::FromTheme,
        ),
        (
            "contrast",
            &["--contrast"][..],
            "--tw-contrast",
            "contrast",
            DefaultPolicy::FromTheme,
        ),
        (
            "grayscale",
            &["--grayscale"][..],
            "--tw-grayscale",
            "grayscale",
            DefaultPolicy::Static("100%"),
        ),
        (
            "invert",
            &["--invert"][..],
            "--tw-invert",
            "invert",
            DefaultPolicy::Static("100%"),
        ),
        (
            "saturate",
            &["--saturate"][..],
            "--tw-saturate",
            "saturate",
            DefaultPolicy::FromTheme,
        ),
        (
            "sepia",
            &["--sepia"][..],
            "--tw-sepia",
            "sepia",
            DefaultPolicy::Static("100%"),
        ),
    ] {
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: keys,
                supports_negative: false,
                supports_fractions: false,
                default_value: default_policy,
                handle_bare: Some(bare_pct),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(move |_, v, _| Some(filter_decls(slot, format!("{css_fn}({v})")))),
            },
        );
    }
    for (root, keys, slot, css_fn, default_policy) in [
        (
            "backdrop-brightness",
            &["--backdrop-brightness", "--brightness"][..],
            "--tw-backdrop-brightness",
            "brightness",
            DefaultPolicy::FromTheme,
        ),
        (
            "backdrop-contrast",
            &["--backdrop-contrast", "--contrast"][..],
            "--tw-backdrop-contrast",
            "contrast",
            DefaultPolicy::FromTheme,
        ),
        (
            "backdrop-grayscale",
            &["--backdrop-grayscale", "--grayscale"][..],
            "--tw-backdrop-grayscale",
            "grayscale",
            DefaultPolicy::Static("100%"),
        ),
        (
            "backdrop-invert",
            &["--backdrop-invert", "--invert"][..],
            "--tw-backdrop-invert",
            "invert",
            DefaultPolicy::Static("100%"),
        ),
        (
            "backdrop-saturate",
            &["--backdrop-saturate", "--saturate"][..],
            "--tw-backdrop-saturate",
            "saturate",
            DefaultPolicy::FromTheme,
        ),
        (
            "backdrop-sepia",
            &["--backdrop-sepia", "--sepia"][..],
            "--tw-backdrop-sepia",
            "sepia",
            DefaultPolicy::Static("100%"),
        ),
    ] {
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: keys,
                supports_negative: false,
                supports_fractions: false,
                default_value: default_policy,
                handle_bare: Some(bare_pct),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(move |_, v, _| {
                    Some(backdrop_decls(slot, format!("{css_fn}({v})")))
                }),
            },
        );
    }

    reg.theme_functional(
        "hue-rotate",
        ThemeFunctionalSpec {
            theme_keys: &["--hue-rotate"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_deg),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(filter_decls("--tw-hue-rotate", format!("hue-rotate({v})")))
            }),
        },
    );
    reg.theme_functional(
        "backdrop-hue-rotate",
        ThemeFunctionalSpec {
            theme_keys: &["--backdrop-hue-rotate", "--hue-rotate"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_deg),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(backdrop_decls(
                    "--tw-backdrop-hue-rotate",
                    format!("hue-rotate({v})"),
                ))
            }),
        },
    );
    reg.theme_functional(
        "backdrop-opacity",
        ThemeFunctionalSpec {
            theme_keys: &["--backdrop-opacity", "--opacity"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_opacity_pct),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(backdrop_decls(
                    "--tw-backdrop-opacity",
                    format!("opacity({v})"),
                ))
            }),
        },
    );
    reg.theme_functional(
        "opacity",
        ThemeFunctionalSpec {
            theme_keys: &["--opacity"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_opacity_pct),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("opacity", v)])),
        },
    );

    // 3. 变换 translate* / scale* / rotate* / skew* / transform / zoom
    reg.spacing(
        "translate",
        &["--translate", "--spacing"],
        true,
        true,
        None,
        |v| {
            vec![
                at_root_properties(TRANSLATE_PROPS),
                AstNode::decl("--tw-translate-x", v.clone()),
                AstNode::decl("--tw-translate-y", v),
                AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
            ]
        },
    );
    for (root, slot) in [
        ("translate-x", "--tw-translate-x"),
        ("translate-y", "--tw-translate-y"),
    ] {
        reg.spacing(
            root,
            &["--translate", "--spacing"],
            true,
            true,
            None,
            move |v| {
                vec![
                    at_root_properties(TRANSLATE_PROPS),
                    AstNode::decl(slot, v),
                    AstNode::decl("translate", "var(--tw-translate-x) var(--tw-translate-y)"),
                ]
            },
        );
    }
    reg.spacing(
        "translate-z",
        &["--translate", "--spacing"],
        true,
        false,
        None,
        |v| {
            vec![
                at_root_properties(TRANSLATE_PROPS),
                AstNode::decl("--tw-translate-z", v),
                AstNode::decl(
                    "translate",
                    "var(--tw-translate-x) var(--tw-translate-y) var(--tw-translate-z)",
                ),
            ]
        },
    );

    reg.functional_signed("scale", |theme, arg, negative| {
        if arg.modifier.is_some() {
            return None;
        }
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, .. } => {
                let v = if negative {
                    format!("calc({value} * -1)")
                } else {
                    value.clone()
                };
                Some(vec![AstNode::decl("scale", v)])
            }
            FunctionalValue::Named { value, .. } => {
                let base = theme
                    .resolve_prefix("--scale", value)
                    .or_else(|| is_positive_int(value).then(|| format!("{value}%")))?;
                let v = if negative {
                    format!("calc({base} * -1)")
                } else {
                    base
                };
                Some(vec![
                    at_root_properties(SCALE_PROPS),
                    AstNode::decl("--tw-scale-x", v.clone()),
                    AstNode::decl("--tw-scale-y", v.clone()),
                    AstNode::decl("--tw-scale-z", v),
                    AstNode::decl("scale", "var(--tw-scale-x) var(--tw-scale-y)"),
                ])
            }
        }
    });
    for (root, slot, scale_val) in [
        (
            "scale-x",
            "--tw-scale-x",
            "var(--tw-scale-x) var(--tw-scale-y)",
        ),
        (
            "scale-y",
            "--tw-scale-y",
            "var(--tw-scale-x) var(--tw-scale-y)",
        ),
        (
            "scale-z",
            "--tw-scale-z",
            "var(--tw-scale-x) var(--tw-scale-y) var(--tw-scale-z)",
        ),
    ] {
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: &["--scale"],
                supports_negative: true,
                supports_fractions: false,
                default_value: DefaultPolicy::FromTheme,
                handle_bare: Some(bare_pct),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(move |_, v, _| {
                    Some(vec![
                        at_root_properties(SCALE_PROPS),
                        AstNode::decl(slot, v),
                        AstNode::decl("scale", scale_val),
                    ])
                }),
            },
        );
    }

    reg.functional_signed("rotate", |theme, arg, negative| {
        if arg.modifier.is_some() {
            return None;
        }
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["angle", "vector"]));
                if dt == Some("vector") {
                    return Some(vec![AstNode::decl(
                        "rotate",
                        format!("{value} var(--tw-rotate)"),
                    )]);
                }
                let v = if negative {
                    format!("calc({value} * -1)")
                } else {
                    value.clone()
                };
                Some(vec![AstNode::decl("rotate", v)])
            }
            FunctionalValue::Named { value, .. } => {
                let base = theme
                    .resolve_prefix("--rotate", value)
                    .or_else(|| is_positive_int(value).then(|| format!("{value}deg")))?;
                let v = if negative {
                    format!("calc({base} * -1)")
                } else {
                    base
                };
                Some(vec![AstNode::decl("rotate", v)])
            }
        }
    });
    for (root, slot, axis_upper) in [
        ("rotate-x", "--tw-rotate-x", "X"),
        ("rotate-y", "--tw-rotate-y", "Y"),
        ("rotate-z", "--tw-rotate-z", "Z"),
    ] {
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: &["--rotate"],
                supports_negative: true,
                supports_fractions: false,
                default_value: DefaultPolicy::FromTheme,
                handle_bare: Some(bare_deg),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(move |_, v, _| {
                    Some(vec![
                        at_root_properties(TRANSFORM_PROPS),
                        AstNode::decl(slot, format!("rotate{axis_upper}({v})")),
                        AstNode::decl("transform", TRANSFORM_VALUE),
                    ])
                }),
            },
        );
    }
    reg.theme_functional(
        "skew",
        ThemeFunctionalSpec {
            theme_keys: &["--skew"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_deg),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(TRANSFORM_PROPS),
                    AstNode::decl("--tw-skew-x", format!("skewX({v})")),
                    AstNode::decl("--tw-skew-y", format!("skewY({v})")),
                    AstNode::decl("transform", TRANSFORM_VALUE),
                ])
            }),
        },
    );
    for (root, slot, fn_name) in [
        ("skew-x", "--tw-skew-x", "skewX"),
        ("skew-y", "--tw-skew-y", "skewY"),
    ] {
        reg.theme_functional(
            root,
            ThemeFunctionalSpec {
                theme_keys: &["--skew"],
                supports_negative: true,
                supports_fractions: false,
                default_value: DefaultPolicy::FromTheme,
                handle_bare: Some(bare_deg),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(move |_, v, _| {
                    Some(vec![
                        at_root_properties(TRANSFORM_PROPS),
                        AstNode::decl(slot, format!("{fn_name}({v})")),
                        AstNode::decl("transform", TRANSFORM_VALUE),
                    ])
                }),
            },
        );
    }
    reg.functional("transform", |_, arg| {
        if arg.modifier.is_some() {
            return None;
        }
        let css = match arg.value.as_ref() {
            None => TRANSFORM_VALUE.to_owned(),
            Some(FunctionalValue::Arbitrary { value, .. }) => value.clone(),
            Some(FunctionalValue::Named { .. }) => return None,
        };
        Some(vec![
            at_root_properties(TRANSFORM_PROPS),
            AstNode::decl("transform", css),
        ])
    });
    reg.theme_functional(
        "zoom",
        ThemeFunctionalSpec {
            theme_keys: &[],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_pct),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("zoom", v)])),
        },
    );

    // 4. 过渡 / 动效 / 杂项：transition / delay / duration / ease / animate / will-change / contain / content
    reg.theme_functional(
        "transition",
        ThemeFunctionalSpec {
            theme_keys: &["--transition-property"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::Static(TRANSITION_DEFAULT),
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|theme, v| {
                let (tf, dur) = transition_timing_and_duration(theme);
                match v {
                    "none" => Some(vec![AstNode::decl("transition-property", "none")]),
                    "all" => Some(vec![
                        AstNode::decl("transition-property", "all"),
                        AstNode::decl("transition-timing-function", tf),
                        AstNode::decl("transition-duration", dur),
                    ]),
                    "colors" => Some(vec![
                        AstNode::decl("transition-property", TRANSITION_COLORS),
                        AstNode::decl("transition-timing-function", tf),
                        AstNode::decl("transition-duration", dur),
                    ]),
                    "opacity" => Some(vec![
                        AstNode::decl("transition-property", "opacity"),
                        AstNode::decl("transition-timing-function", tf),
                        AstNode::decl("transition-duration", dur),
                    ]),
                    "shadow" => Some(vec![
                        AstNode::decl("transition-property", "box-shadow"),
                        AstNode::decl("transition-timing-function", tf),
                        AstNode::decl("transition-duration", dur),
                    ]),
                    "transform" => Some(vec![
                        AstNode::decl("transition-property", "transform, translate, scale, rotate"),
                        AstNode::decl("transition-timing-function", tf),
                        AstNode::decl("transition-duration", dur),
                    ]),
                    _ => None,
                }
            }),
            handle: Box::new(|theme, v, _| {
                let (tf, dur) = transition_timing_and_duration(theme);
                Some(vec![
                    AstNode::decl("transition-property", v),
                    AstNode::decl("transition-timing-function", tf),
                    AstNode::decl("transition-duration", dur),
                ])
            }),
        },
    );
    reg.theme_functional(
        "delay",
        ThemeFunctionalSpec {
            theme_keys: &["--transition-delay"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_ms),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("transition-delay", v)])),
        },
    );
    reg.functional("duration", |theme, arg| {
        if arg.modifier.is_some() {
            return None;
        }
        let val = arg.value.as_ref()?;
        let css = match val {
            FunctionalValue::Arbitrary { value, .. } => value.clone(),
            FunctionalValue::Named { value, fraction } => {
                let lookup = fraction.as_deref().unwrap_or(value.as_str());
                theme
                    .resolve_prefix("--transition-duration", lookup)
                    .or_else(|| is_positive_int(value).then(|| format!("{value}ms")))?
            }
        };
        Some(vec![
            at_root_properties(&["--tw-duration"]),
            AstNode::decl("--tw-duration", css.clone()),
            AstNode::decl("transition-duration", css),
        ])
    });
    reg.theme_functional(
        "ease",
        ThemeFunctionalSpec {
            theme_keys: &["--ease"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| match v {
                "initial" => Some(vec![
                    at_root_properties(&["--tw-ease"]),
                    AstNode::decl("--tw-ease", "initial"),
                ]),
                "linear" => Some(vec![
                    at_root_properties(&["--tw-ease"]),
                    AstNode::decl("--tw-ease", "linear"),
                    AstNode::decl("transition-timing-function", "linear"),
                ]),
                _ => None,
            }),
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(&["--tw-ease"]),
                    AstNode::decl("--tw-ease", v.clone()),
                    AstNode::decl("transition-timing-function", v),
                ])
            }),
        },
    );
    reg.theme_functional(
        "animate",
        ThemeFunctionalSpec {
            theme_keys: &["--animate"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: Some(|_, v| {
                (v == "none").then(|| vec![AstNode::decl("animation", "none")])
            }),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("animation", v)])),
        },
    );
    reg.theme_functional(
        "will-change",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("will-change", v)]),
    );
    reg.theme_functional(
        "contain",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("contain", v)]),
    );
    reg.theme_functional(
        "content",
        ThemeFunctionalSpec::simple(&["--content"], |v| {
            vec![
                at_root_properties(&["--tw-content"]),
                AstNode::decl("--tw-content", v),
                AstNode::decl("content", "var(--tw-content)"),
            ]
        }),
    );
}
