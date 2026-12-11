//! 边框、圆角、分割线、轮廓、光环、背景/渐变、填充/描边与排版功能工具注册。

use crate::candidate::CandidateModifier;
use crate::order::AstNode;
use crate::properties::at_root_properties;

use super::infer::infer_data_type;
use super::registry::{DefaultPolicy, FunctionalValue, ThemeFunctionalSpec, UtilityRegistry};
use super::{
    ThemeLookup, apply_color_modifier, as_color, is_positive_int, is_valid_spacing_multiplier,
};

const WHERE_NOT_LAST_CHILD: &str = ":where(& > :not(:last-child))";

pub(super) const SHADOW_RING_PROPS: &[&str] = &[
    "--tw-shadow",
    "--tw-shadow-color",
    "--tw-shadow-alpha",
    "--tw-inset-shadow",
    "--tw-inset-shadow-color",
    "--tw-inset-shadow-alpha",
    "--tw-ring-color",
    "--tw-ring-shadow",
    "--tw-inset-ring-color",
    "--tw-inset-ring-shadow",
    "--tw-ring-inset",
    "--tw-ring-offset-width",
    "--tw-ring-offset-color",
    "--tw-ring-offset-shadow",
];

pub(super) const BOX_SHADOW_VALUE: &str = "var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow)";

const GRADIENT_PROPS: &[&str] = &[
    "--tw-gradient-position",
    "--tw-gradient-from",
    "--tw-gradient-via",
    "--tw-gradient-to",
    "--tw-gradient-stops",
    "--tw-gradient-via-stops",
    "--tw-gradient-from-position",
    "--tw-gradient-via-position",
    "--tw-gradient-to-position",
];

fn bare_px(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_positive_int(value).then(|| format!("{value}px"))
}

fn gradient_interpolation_modifier(modifier: Option<&CandidateModifier>) -> String {
    match modifier {
        None => "in oklab".to_owned(),
        Some(m) if m.arbitrary => m.value.clone(),
        Some(m) => match m.value.as_str() {
            "longer" | "shorter" | "increasing" | "decreasing" => {
                format!("in oklch {} hue", m.value)
            }
            other => format!("in {other}"),
        },
    }
}

fn resolve_text_line_height_modifier(
    theme: &ThemeLookup,
    modifier: &CandidateModifier,
) -> Option<String> {
    if modifier.arbitrary {
        return Some(modifier.value.clone());
    }
    if let Some(lh) = theme.resolve_prefix("--leading", &modifier.value) {
        return Some(lh);
    }
    if is_valid_spacing_multiplier(&modifier.value) {
        theme.resolve_var("--spacing")?;
        return Some(format!("--spacing({})", modifier.value));
    }
    if modifier.value == "none" {
        return Some("1".to_owned());
    }
    None
}

fn register_border_side(
    reg: &mut UtilityRegistry,
    root: &'static str,
    style_prop: &'static str,
    width_prop: &'static str,
    color_prop: &'static str,
) {
    reg.functional(root, move |theme, arg| {
        let emit_width = |w: String| {
            vec![
                at_root_properties(&["--tw-border-style"]),
                AstNode::decl(style_prop, "var(--tw-border-style)"),
                AstNode::decl(width_prop, w),
            ]
        };
        let Some(val) = arg.value.as_ref() else {
            if arg.modifier.is_some() {
                return None;
            }
            let w = theme
                .get_var("--default-border-width")
                .unwrap_or("1px")
                .to_owned();
            return Some(emit_width(w));
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color", "line-width", "length"]));
                if matches!(dt, Some("line-width" | "length")) {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(emit_width(value.clone()));
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl(color_prop, color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) =
                    as_color(theme, value, arg.modifier, &["--border-color", "--color"])
                {
                    return Some(vec![AstNode::decl(color_prop, color)]);
                }
                if arg.modifier.is_some() {
                    return None;
                }
                if let Some(w) = theme.resolve_prefix("--border-width", value) {
                    return Some(emit_width(w));
                }
                if is_positive_int(value) {
                    return Some(emit_width(format!("{value}px")));
                }
                None
            }
        }
    });
}

fn register_gradient_stop(
    reg: &mut UtilityRegistry,
    root: &'static str,
    emit_color: fn(String) -> Vec<AstNode>,
    emit_position: fn(String) -> Vec<AstNode>,
) {
    reg.functional(root, move |theme, arg| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color", "length", "percentage"]));
                if matches!(dt, Some("length" | "percentage")) {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(emit_position(value.clone()));
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(emit_color(color))
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--background-color", "--color"],
                ) {
                    return Some(emit_color(color));
                }
                if arg.modifier.is_some() {
                    return None;
                }
                if let Some(pos) = theme.resolve_prefix("--gradient-color-stop-positions", value) {
                    return Some(emit_position(pos));
                }
                if let Some(num) = value.strip_suffix('%')
                    && is_positive_int(num)
                {
                    return Some(emit_position(value.clone()));
                }
                None
            }
        }
    });
}

pub(super) fn register_borders_color_text(reg: &mut UtilityRegistry) {
    // 1. 纯颜色 s() 组合子：accent / caret / divide / placeholder / scrollbar-{thumb,track}
    reg.color("accent", &["--accent-color", "--color"], |c| {
        vec![AstNode::decl("accent-color", c)]
    });
    reg.color("caret", &["--caret-color", "--color"], |c| {
        vec![AstNode::decl("caret-color", c)]
    });
    reg.color(
        "divide",
        &["--divide-color", "--border-color", "--color"],
        |c| {
            vec![AstNode::Rule {
                selector: WHERE_NOT_LAST_CHILD.to_owned(),
                nodes: vec![
                    AstNode::decl("--tw-sort", "divide-color"),
                    AstNode::decl("border-color", c),
                ],
            }]
        },
    );
    reg.color("placeholder", &["--placeholder-color", "--color"], |c| {
        vec![AstNode::Rule {
            selector: "&::placeholder".to_owned(),
            nodes: vec![
                AstNode::decl("--tw-sort", "placeholder-color"),
                AstNode::decl("color", c),
            ],
        }]
    });
    reg.color("scrollbar-thumb", &["--color"], |c| {
        vec![
            at_root_properties(&["--tw-scrollbar-thumb", "--tw-scrollbar-track"]),
            AstNode::decl("--tw-scrollbar-thumb", c),
            AstNode::decl(
                "scrollbar-color",
                "var(--tw-scrollbar-thumb) var(--tw-scrollbar-track)",
            ),
        ]
    });
    reg.color("scrollbar-track", &["--color"], |c| {
        vec![
            at_root_properties(&["--tw-scrollbar-thumb", "--tw-scrollbar-track"]),
            AstNode::decl("--tw-scrollbar-track", c),
            AstNode::decl(
                "scrollbar-color",
                "var(--tw-scrollbar-thumb) var(--tw-scrollbar-track)",
            ),
        ]
    });

    // 2. 圆角 rounded*（15 根）
    for (root, props) in [
        ("rounded", &["border-radius"][..]),
        (
            "rounded-s",
            &["border-start-start-radius", "border-end-start-radius"][..],
        ),
        (
            "rounded-e",
            &["border-start-end-radius", "border-end-end-radius"][..],
        ),
        (
            "rounded-t",
            &["border-top-left-radius", "border-top-right-radius"][..],
        ),
        (
            "rounded-r",
            &["border-top-right-radius", "border-bottom-right-radius"][..],
        ),
        (
            "rounded-b",
            &["border-bottom-right-radius", "border-bottom-left-radius"][..],
        ),
        (
            "rounded-l",
            &["border-top-left-radius", "border-bottom-left-radius"][..],
        ),
        ("rounded-ss", &["border-start-start-radius"][..]),
        ("rounded-se", &["border-start-end-radius"][..]),
        ("rounded-ee", &["border-end-end-radius"][..]),
        ("rounded-es", &["border-end-start-radius"][..]),
        ("rounded-tl", &["border-top-left-radius"][..]),
        ("rounded-tr", &["border-top-right-radius"][..]),
        ("rounded-br", &["border-bottom-right-radius"][..]),
        ("rounded-bl", &["border-bottom-left-radius"][..]),
    ] {
        // 用小静态闭包映射 none / full；按 props 长度派发，避免捕获非 static。
        reg.functional(root, move |theme, arg| {
            let emit = |css: &str| {
                props
                    .iter()
                    .map(|&p| AstNode::decl(p, css))
                    .collect::<Vec<_>>()
            };
            match arg.value.as_ref() {
                None => {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    let v = theme.resolve_bare(&["--radius"])?;
                    Some(emit(&v))
                }
                Some(FunctionalValue::Arbitrary { value, .. }) => {
                    arg.modifier.is_none().then(|| emit(value))
                }
                Some(FunctionalValue::Named { value, fraction }) => {
                    let lookup = fraction.as_deref().unwrap_or(value.as_str());
                    if let Some(v) = theme.resolve_prefix("--radius", lookup) {
                        if arg.modifier.is_some() && fraction.is_none() {
                            return None;
                        }
                        return Some(emit(&v));
                    }
                    if arg.modifier.is_some() {
                        return None;
                    }
                    match value.as_str() {
                        "none" => Some(emit("0")),
                        "full" => Some(emit("calc(infinity * 1px)")),
                        _ => None,
                    }
                }
            }
        });
    }

    // 3. 边框 border*（11 根）与分割线 divide-x / divide-y
    for (root, style_p, width_p, color_p) in [
        ("border", "border-style", "border-width", "border-color"),
        (
            "border-x",
            "border-inline-style",
            "border-inline-width",
            "border-inline-color",
        ),
        (
            "border-y",
            "border-block-style",
            "border-block-width",
            "border-block-color",
        ),
        (
            "border-s",
            "border-inline-start-style",
            "border-inline-start-width",
            "border-inline-start-color",
        ),
        (
            "border-e",
            "border-inline-end-style",
            "border-inline-end-width",
            "border-inline-end-color",
        ),
        (
            "border-bs",
            "border-block-start-style",
            "border-block-start-width",
            "border-block-start-color",
        ),
        (
            "border-be",
            "border-block-end-style",
            "border-block-end-width",
            "border-block-end-color",
        ),
        (
            "border-t",
            "border-top-style",
            "border-top-width",
            "border-top-color",
        ),
        (
            "border-r",
            "border-right-style",
            "border-right-width",
            "border-right-color",
        ),
        (
            "border-b",
            "border-bottom-style",
            "border-bottom-width",
            "border-bottom-color",
        ),
        (
            "border-l",
            "border-left-style",
            "border-left-width",
            "border-left-color",
        ),
    ] {
        register_border_side(reg, root, style_p, width_p, color_p);
    }

    reg.theme_functional(
        "divide-x",
        ThemeFunctionalSpec {
            theme_keys: &["--divide-width", "--border-width"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::ThemeGet("--default-border-width", "1px"),
            handle_bare: Some(bare_px),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(&["--tw-divide-x-reverse"]),
                    AstNode::Rule {
                        selector: WHERE_NOT_LAST_CHILD.to_owned(),
                        nodes: vec![
                            AstNode::decl("--tw-sort", "divide-x-width"),
                            at_root_properties(&["--tw-border-style"]),
                            AstNode::decl("--tw-divide-x-reverse", "0"),
                            AstNode::decl("border-inline-style", "var(--tw-border-style)"),
                            AstNode::decl(
                                "border-inline-start-width",
                                format!("calc({v} * var(--tw-divide-x-reverse))"),
                            ),
                            AstNode::decl(
                                "border-inline-end-width",
                                format!("calc({v} * calc(1 - var(--tw-divide-x-reverse)))"),
                            ),
                        ],
                    },
                ])
            }),
        },
    );
    reg.theme_functional(
        "divide-y",
        ThemeFunctionalSpec {
            theme_keys: &["--divide-width", "--border-width"],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::ThemeGet("--default-border-width", "1px"),
            handle_bare: Some(bare_px),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(&["--tw-divide-y-reverse"]),
                    AstNode::Rule {
                        selector: WHERE_NOT_LAST_CHILD.to_owned(),
                        nodes: vec![
                            AstNode::decl("--tw-sort", "divide-y-width"),
                            at_root_properties(&["--tw-border-style"]),
                            AstNode::decl("--tw-divide-y-reverse", "0"),
                            AstNode::decl("border-bottom-style", "var(--tw-border-style)"),
                            AstNode::decl("border-top-style", "var(--tw-border-style)"),
                            AstNode::decl(
                                "border-top-width",
                                format!("calc({v} * var(--tw-divide-y-reverse))"),
                            ),
                            AstNode::decl(
                                "border-bottom-width",
                                format!("calc({v} * calc(1 - var(--tw-divide-y-reverse)))"),
                            ),
                        ],
                    },
                ])
            }),
        },
    );

    // 4. 轮廓 outline / outline-offset
    reg.functional("outline", |theme, arg| {
        let emit_width = |w: String| {
            vec![
                at_root_properties(&["--tw-outline-style"]),
                AstNode::decl("outline-style", "var(--tw-outline-style)"),
                AstNode::decl("outline-width", w),
            ]
        };
        let Some(val) = arg.value.as_ref() else {
            if arg.modifier.is_some() {
                return None;
            }
            let w = theme
                .get_var("--default-outline-width")
                .unwrap_or("1px")
                .to_owned();
            return Some(emit_width(w));
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type.as_deref().or_else(|| {
                    infer_data_type(value, &["color", "length", "number", "percentage"])
                });
                if matches!(dt, Some("length" | "number" | "percentage")) {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(emit_width(value.clone()));
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl("outline-color", color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) =
                    as_color(theme, value, arg.modifier, &["--outline-color", "--color"])
                {
                    return Some(vec![AstNode::decl("outline-color", color)]);
                }
                if arg.modifier.is_some() {
                    return None;
                }
                if let Some(w) = theme.resolve_prefix("--outline-width", value) {
                    return Some(emit_width(w));
                }
                if is_positive_int(value) {
                    return Some(emit_width(format!("{value}px")));
                }
                None
            }
        }
    });
    reg.theme_functional(
        "outline-offset",
        ThemeFunctionalSpec {
            theme_keys: &["--outline-offset"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_px),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("outline-offset", v)])),
        },
    );

    // 5. ring / inset-ring / ring-offset（对齐 --default-ring-color 与 --default-ring-width）
    reg.functional("ring", |theme, arg| {
        let default_color = theme.get_var("--default-ring-color").unwrap_or("currentcolor");
        let emit_width = |w: String| {
            vec![
                at_root_properties(SHADOW_RING_PROPS),
                AstNode::decl(
                    "--tw-ring-shadow",
                    format!(
                        "var(--tw-ring-inset, ) 0 0 0 calc({w} + var(--tw-ring-offset-width)) var(--tw-ring-color, {default_color})"
                    ),
                ),
                AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
            ]
        };
        let Some(val) = arg.value.as_ref() else {
            if arg.modifier.is_some() {
                return None;
            }
            let w = theme
                .get_var("--default-ring-width")
                .unwrap_or("1px")
                .to_owned();
            return Some(emit_width(w));
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color", "length"]));
                if dt == Some("length") {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(emit_width(value.clone()));
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl("--tw-ring-color", color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) =
                    as_color(theme, value, arg.modifier, &["--ring-color", "--color"])
                {
                    return Some(vec![AstNode::decl("--tw-ring-color", color)]);
                }
                if arg.modifier.is_some() {
                    return None;
                }
                let w = theme
                    .resolve_prefix("--ring-width", value)
                    .or_else(|| is_positive_int(value).then(|| format!("{value}px")))?;
                Some(emit_width(w))
            }
        }
    });
    reg.functional("inset-ring", |theme, arg| {
        let emit_width = |w: String| {
            vec![
                at_root_properties(SHADOW_RING_PROPS),
                AstNode::decl(
                    "--tw-inset-ring-shadow",
                    format!("inset 0 0 0 {w} var(--tw-inset-ring-color, currentcolor)"),
                ),
                AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
            ]
        };
        let Some(val) = arg.value.as_ref() else {
            return arg.modifier.is_none().then(|| emit_width("1px".to_owned()));
        };
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color", "length"]));
                if dt == Some("length") {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(emit_width(value.clone()));
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl("--tw-inset-ring-color", color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) =
                    as_color(theme, value, arg.modifier, &["--ring-color", "--color"])
                {
                    return Some(vec![AstNode::decl("--tw-inset-ring-color", color)]);
                }
                if arg.modifier.is_some() {
                    return None;
                }
                let w = theme
                    .resolve_prefix("--ring-width", value)
                    .or_else(|| is_positive_int(value).then(|| format!("{value}px")))?;
                Some(emit_width(w))
            }
        }
    });
    reg.functional("ring-offset", |theme, arg| {
        const OFFSET_SHADOW: &str =
            "var(--tw-ring-inset, ) 0 0 0 var(--tw-ring-offset-width) var(--tw-ring-offset-color)";
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color", "length"]));
                if dt == Some("length") {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(vec![
                        AstNode::decl("--tw-ring-offset-width", value.clone()),
                        AstNode::decl("--tw-ring-offset-shadow", OFFSET_SHADOW),
                    ]);
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl("--tw-ring-offset-color", color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(w) = theme.resolve_prefix("--ring-offset-width", value) {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(vec![
                        AstNode::decl("--tw-ring-offset-width", w),
                        AstNode::decl("--tw-ring-offset-shadow", OFFSET_SHADOW),
                    ]);
                }
                if is_positive_int(value) {
                    if arg.modifier.is_some() {
                        return None;
                    }
                    return Some(vec![
                        AstNode::decl("--tw-ring-offset-width", format!("{value}px")),
                        AstNode::decl("--tw-ring-offset-shadow", OFFSET_SHADOW),
                    ]);
                }
                let color = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--ring-offset-color", "--color"],
                )?;
                Some(vec![AstNode::decl("--tw-ring-offset-color", color)])
            }
        }
    });

    // 6. 背景与渐变 bg / bg-size / bg-position / bg-linear / bg-radial / bg-conic / from / via / to
    reg.theme_functional(
        "bg-size",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("background-size", v)]),
    );
    reg.theme_functional(
        "bg-position",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("background-position", v)]),
    );
    reg.functional("bg", |theme, arg| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type.as_deref().or_else(|| {
                    infer_data_type(
                        value,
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
                });
                match dt {
                    Some("percentage" | "position") => arg
                        .modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-position", value.clone())]),
                    Some("bg-size" | "length" | "size") => arg
                        .modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-size", value.clone())]),
                    Some("image" | "url") => arg
                        .modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("background-image", value.clone())]),
                    _ => {
                        let color = apply_color_modifier(theme, value, arg.modifier)?;
                        Some(vec![AstNode::decl("background-color", color)])
                    }
                }
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--background-color", "--color"],
                ) {
                    return Some(vec![AstNode::decl("background-color", color)]);
                }
                if arg.modifier.is_some() {
                    return None;
                }
                let img = theme.resolve_prefix("--background-image", value)?;
                Some(vec![AstNode::decl("background-image", img)])
            }
        }
    });
    reg.functional_signed("bg-linear", |_, arg, negative| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                if arg.modifier.is_some() {
                    return None;
                }
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["angle"]));
                let pos = if dt == Some("angle") {
                    if negative {
                        format!("calc({value} * -1)")
                    } else {
                        value.clone()
                    }
                } else if negative {
                    return None;
                } else {
                    value.clone()
                };
                Some(vec![
                    AstNode::decl("--tw-gradient-position", pos.clone()),
                    AstNode::decl(
                        "background-image",
                        format!("linear-gradient(var(--tw-gradient-stops,{pos}))"),
                    ),
                ])
            }
            FunctionalValue::Named { value, .. } => {
                let dir = if !negative {
                    match value.as_str() {
                        "to-t" => Some("to top".to_owned()),
                        "to-tr" => Some("to top right".to_owned()),
                        "to-r" => Some("to right".to_owned()),
                        "to-br" => Some("to bottom right".to_owned()),
                        "to-b" => Some("to bottom".to_owned()),
                        "to-bl" => Some("to bottom left".to_owned()),
                        "to-l" => Some("to left".to_owned()),
                        "to-tl" => Some("to top left".to_owned()),
                        _ => None,
                    }
                } else {
                    None
                };
                let angle_or_dir = match dir {
                    Some(d) => d,
                    None if is_positive_int(value) => {
                        if negative {
                            format!("calc({value}deg * -1)")
                        } else {
                            format!("{value}deg")
                        }
                    }
                    None => return None,
                };
                let interp = gradient_interpolation_modifier(arg.modifier);
                Some(vec![
                    AstNode::decl("--tw-gradient-position", angle_or_dir.clone()),
                    AstNode::AtRule {
                        name: "@supports".to_owned(),
                        params: "(background-image: linear-gradient(in lab, red, red))".to_owned(),
                        nodes: vec![AstNode::decl(
                            "--tw-gradient-position",
                            format!("{angle_or_dir} {interp}"),
                        )],
                    },
                    AstNode::decl(
                        "background-image",
                        "linear-gradient(var(--tw-gradient-stops))",
                    ),
                ])
            }
        }
    });
    reg.functional_signed("bg-conic", |_, arg, negative| {
        if let Some(FunctionalValue::Arbitrary { value, .. }) = arg.value.as_ref() {
            if arg.modifier.is_some() {
                return None;
            }
            return Some(vec![
                AstNode::decl("--tw-gradient-position", value.clone()),
                AstNode::decl(
                    "background-image",
                    format!("conic-gradient(var(--tw-gradient-stops,{value}))"),
                ),
            ]);
        }
        let interp = gradient_interpolation_modifier(arg.modifier);
        let Some(val) = arg.value.as_ref() else {
            return Some(vec![
                AstNode::decl("--tw-gradient-position", interp),
                AstNode::decl(
                    "background-image",
                    "conic-gradient(var(--tw-gradient-stops))",
                ),
            ]);
        };
        let FunctionalValue::Named { value, .. } = val else {
            return None;
        };
        if !is_positive_int(value) {
            return None;
        }
        let deg = if negative {
            format!("calc({value}deg * -1)")
        } else {
            format!("{value}deg")
        };
        Some(vec![
            AstNode::decl("--tw-gradient-position", format!("from {deg} {interp}")),
            AstNode::decl(
                "background-image",
                "conic-gradient(var(--tw-gradient-stops))",
            ),
        ])
    });
    reg.functional("bg-radial", |_, arg| {
        let Some(val) = arg.value.as_ref() else {
            let interp = gradient_interpolation_modifier(arg.modifier);
            return Some(vec![
                AstNode::decl("--tw-gradient-position", interp),
                AstNode::decl(
                    "background-image",
                    "radial-gradient(var(--tw-gradient-stops))",
                ),
            ]);
        };
        if let FunctionalValue::Arbitrary { value, .. } = val {
            if arg.modifier.is_some() {
                return None;
            }
            return Some(vec![
                AstNode::decl("--tw-gradient-position", value.clone()),
                AstNode::decl(
                    "background-image",
                    format!("radial-gradient(var(--tw-gradient-stops,{value}))"),
                ),
            ]);
        }
        None
    });

    const STOPS_FALLBACK: &str = "var(--tw-gradient-via-stops, var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-to) var(--tw-gradient-to-position))";
    const VIA_STOPS: &str = "var(--tw-gradient-position), var(--tw-gradient-from) var(--tw-gradient-from-position), var(--tw-gradient-via) var(--tw-gradient-via-position), var(--tw-gradient-to) var(--tw-gradient-to-position)";
    register_gradient_stop(
        reg,
        "from",
        |c| {
            vec![
                at_root_properties(GRADIENT_PROPS),
                AstNode::decl("--tw-sort", "--tw-gradient-from"),
                AstNode::decl("--tw-gradient-from", c),
                AstNode::decl("--tw-gradient-stops", STOPS_FALLBACK),
            ]
        },
        |p| {
            vec![
                at_root_properties(GRADIENT_PROPS),
                AstNode::decl("--tw-gradient-from-position", p),
            ]
        },
    );
    register_gradient_stop(
        reg,
        "via",
        |c| {
            vec![
                at_root_properties(GRADIENT_PROPS),
                AstNode::decl("--tw-sort", "--tw-gradient-via"),
                AstNode::decl("--tw-gradient-via", c),
                AstNode::decl("--tw-gradient-via-stops", VIA_STOPS),
                AstNode::decl("--tw-gradient-stops", "var(--tw-gradient-via-stops)"),
            ]
        },
        |p| {
            vec![
                at_root_properties(GRADIENT_PROPS),
                AstNode::decl("--tw-gradient-via-position", p),
            ]
        },
    );
    register_gradient_stop(
        reg,
        "to",
        |c| {
            vec![
                at_root_properties(GRADIENT_PROPS),
                AstNode::decl("--tw-sort", "--tw-gradient-to"),
                AstNode::decl("--tw-gradient-to", c),
                AstNode::decl("--tw-gradient-stops", STOPS_FALLBACK),
            ]
        },
        |p| {
            vec![
                at_root_properties(GRADIENT_PROPS),
                AstNode::decl("--tw-gradient-to-position", p),
            ]
        },
    );

    // 7. SVG fill / stroke
    reg.functional("fill", |theme, arg| {
        let val = arg.value.as_ref()?;
        let color = match val {
            FunctionalValue::Arbitrary { value, .. } => {
                apply_color_modifier(theme, value, arg.modifier)?
            }
            FunctionalValue::Named { value, .. } => {
                as_color(theme, value, arg.modifier, &["--fill", "--color"])?
            }
        };
        Some(vec![AstNode::decl("fill", color)])
    });
    reg.functional("stroke", |theme, arg| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type.as_deref().or_else(|| {
                    infer_data_type(value, &["color", "number", "length", "percentage"])
                });
                if matches!(dt, Some("number" | "length" | "percentage")) {
                    return arg
                        .modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("stroke-width", value.clone())]);
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl("stroke", color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) = as_color(theme, value, arg.modifier, &["--stroke", "--color"])
                {
                    return Some(vec![AstNode::decl("stroke", color)]);
                }
                if arg.modifier.is_some() {
                    return None;
                }
                if let Some(w) = theme.resolve_prefix("--stroke-width", value) {
                    return Some(vec![AstNode::decl("stroke-width", w)]);
                }
                if is_positive_int(value) {
                    return Some(vec![AstNode::decl("stroke-width", value.clone())]);
                }
                None
            }
        }
    });

    // 8. 排版 font / font-features / font-stretch / decoration / leading / tracking / underline-offset / text
    reg.functional("font", |theme, arg| {
        if arg.modifier.is_some() {
            return None;
        }
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["number", "generic-name", "family-name"]));
                if matches!(dt, Some("generic-name" | "family-name")) {
                    return Some(vec![AstNode::decl("font-family", value.clone())]);
                }
                Some(vec![
                    at_root_properties(&["--tw-font-weight"]),
                    AstNode::decl("--tw-font-weight", value.clone()),
                    AstNode::decl("font-weight", value.clone()),
                ])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some((family, extras)) = theme.resolve_with(
                    value,
                    &["--font"],
                    &["--font-feature-settings", "--font-variation-settings"],
                ) {
                    let mut nodes = vec![AstNode::decl("font-family", family)];
                    for (sub, v) in extras {
                        let prop = match sub {
                            "--font-feature-settings" => "font-feature-settings",
                            "--font-variation-settings" => "font-variation-settings",
                            _ => continue,
                        };
                        nodes.push(AstNode::decl(prop, v));
                    }
                    return Some(nodes);
                }
                let weight = theme.resolve_prefix("--font-weight", value)?;
                Some(vec![
                    at_root_properties(&["--tw-font-weight"]),
                    AstNode::decl("--tw-font-weight", weight.clone()),
                    AstNode::decl("font-weight", weight),
                ])
            }
        }
    });
    reg.theme_functional(
        "font-features",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("font-feature-settings", v)]),
    );
    reg.theme_functional(
        "font-stretch",
        ThemeFunctionalSpec {
            theme_keys: &[],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(|_, value, _| {
                let prefix = value.strip_suffix('%')?;
                let num = crate::ecma::js_number(prefix);
                (num.is_finite() && num.fract() == 0.0 && (50.0..=200.0).contains(&num))
                    .then(|| value.to_owned())
            }),
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("font-stretch", v)])),
        },
    );
    reg.functional("decoration", |theme, arg| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["color", "length", "percentage"]));
                if matches!(dt, Some("length" | "percentage")) {
                    return arg
                        .modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("text-decoration-thickness", value.clone())]);
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl("text-decoration-color", color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(thick) = theme.resolve_prefix("--text-decoration-thickness", value) {
                    return arg
                        .modifier
                        .is_none()
                        .then(|| vec![AstNode::decl("text-decoration-thickness", thick)]);
                }
                if is_positive_int(value) {
                    return arg.modifier.is_none().then(|| {
                        vec![AstNode::decl(
                            "text-decoration-thickness",
                            format!("{value}px"),
                        )]
                    });
                }
                let color = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--text-decoration-color", "--color"],
                )?;
                Some(vec![AstNode::decl("text-decoration-color", color)])
            }
        }
    });
    reg.spacing(
        "leading",
        &["--leading", "--spacing"],
        false,
        false,
        Some(|_, v| {
            (v == "none").then(|| {
                vec![
                    at_root_properties(&["--tw-leading"]),
                    AstNode::decl("--tw-leading", "1"),
                    AstNode::decl("line-height", "1"),
                ]
            })
        }),
        |v| {
            vec![
                at_root_properties(&["--tw-leading"]),
                AstNode::decl("--tw-leading", v.clone()),
                AstNode::decl("line-height", v),
            ]
        },
    );
    reg.theme_functional(
        "tracking",
        ThemeFunctionalSpec {
            theme_keys: &["--tracking"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(&["--tw-tracking"]),
                    AstNode::decl("--tw-tracking", v.clone()),
                    AstNode::decl("letter-spacing", v),
                ])
            }),
        },
    );
    reg.theme_functional(
        "underline-offset",
        ThemeFunctionalSpec {
            theme_keys: &["--text-underline-offset"],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: Some(bare_px),
            handle_negative_bare: None,
            static_values: Some(|_, v| {
                (v == "auto").then(|| vec![AstNode::decl("text-underline-offset", "auto")])
            }),
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("text-underline-offset", v)])),
        },
    );
    reg.functional("text", |theme, arg| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type.as_deref().or_else(|| {
                    infer_data_type(
                        value,
                        &[
                            "color",
                            "length",
                            "percentage",
                            "absolute-size",
                            "relative-size",
                        ],
                    )
                });
                if matches!(
                    dt,
                    Some("size" | "length" | "percentage" | "absolute-size" | "relative-size")
                ) {
                    if let Some(m) = arg.modifier {
                        let lh = resolve_text_line_height_modifier(theme, m)?;
                        return Some(vec![
                            AstNode::decl("font-size", value.clone()),
                            AstNode::decl("line-height", lh),
                        ]);
                    }
                    return Some(vec![AstNode::decl("font-size", value.clone())]);
                }
                let color = apply_color_modifier(theme, value, arg.modifier)?;
                Some(vec![AstNode::decl("color", color)])
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(color) =
                    as_color(theme, value, arg.modifier, &["--text-color", "--color"])
                {
                    return Some(vec![AstNode::decl("color", color)]);
                }
                let (font_size, extras) = theme.resolve_with(
                    value,
                    &["--text"],
                    &["--line-height", "--letter-spacing", "--font-weight"],
                )?;
                if let Some(m) = arg.modifier {
                    let lh = resolve_text_line_height_modifier(theme, m)?;
                    return Some(vec![
                        AstNode::decl("font-size", font_size),
                        AstNode::decl("line-height", lh),
                    ]);
                }
                let mut nodes = vec![AstNode::decl("font-size", font_size)];
                for (sub, v) in extras {
                    match sub {
                        "--line-height" => {
                            nodes.push(AstNode::decl(
                                "line-height",
                                format!("var(--tw-leading, {v})"),
                            ));
                        }
                        "--letter-spacing" => {
                            nodes.push(AstNode::decl(
                                "letter-spacing",
                                format!("var(--tw-tracking, {v})"),
                            ));
                        }
                        "--font-weight" => {
                            nodes.push(AstNode::decl(
                                "font-weight",
                                format!("var(--tw-font-weight, {v})"),
                            ));
                        }
                        _ => {}
                    }
                }
                Some(nodes)
            }
        }
    });
}
