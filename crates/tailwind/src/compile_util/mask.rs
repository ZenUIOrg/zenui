//! Tailwind CSS 4.3.5 `mask*` 全部 25 个功能工具根注册（含 2 个负根）。

use crate::order::AstNode;
use crate::properties::at_root_properties;

use super::infer::infer_data_type;
use super::registry::{DefaultPolicy, FunctionalValue, ThemeFunctionalSpec, UtilityRegistry};
use super::{
    ThemeLookup, apply_color_modifier, as_color, is_positive_int, is_valid_spacing_multiplier,
};

const MASK_BASE_PROPS: &[&str] = &["--tw-mask-linear", "--tw-mask-radial", "--tw-mask-conic"];
const MASK_EDGE_PROPS: &[&str] = &[
    "--tw-mask-left",
    "--tw-mask-right",
    "--tw-mask-bottom",
    "--tw-mask-top",
];
const MASK_LINEAR_PROPS: &[&str] = &[
    "--tw-mask-linear-position",
    "--tw-mask-linear-from-position",
    "--tw-mask-linear-to-position",
    "--tw-mask-linear-from-color",
    "--tw-mask-linear-to-color",
];
const MASK_RADIAL_PROPS: &[&str] = &[
    "--tw-mask-radial-from-position",
    "--tw-mask-radial-to-position",
    "--tw-mask-radial-from-color",
    "--tw-mask-radial-to-color",
    "--tw-mask-radial-shape",
    "--tw-mask-radial-size",
    "--tw-mask-radial-position",
];
const MASK_CONIC_PROPS: &[&str] = &[
    "--tw-mask-conic-position",
    "--tw-mask-conic-from-position",
    "--tw-mask-conic-to-position",
    "--tw-mask-conic-from-color",
    "--tw-mask-conic-to-color",
];

const MASK_IMAGE_VALUE: &str = "var(--tw-mask-linear), var(--tw-mask-radial), var(--tw-mask-conic)";
const MASK_EDGES_VALUE: &str =
    "var(--tw-mask-left), var(--tw-mask-right), var(--tw-mask-bottom), var(--tw-mask-top)";
const MASK_LINEAR_STOPS: &str = "var(--tw-mask-linear-position), var(--tw-mask-linear-from-color) var(--tw-mask-linear-from-position), var(--tw-mask-linear-to-color) var(--tw-mask-linear-to-position)";
const MASK_RADIAL_STOPS: &str = "var(--tw-mask-radial-shape) var(--tw-mask-radial-size) at var(--tw-mask-radial-position), var(--tw-mask-radial-from-color) var(--tw-mask-radial-from-position), var(--tw-mask-radial-to-color) var(--tw-mask-radial-to-position)";
const MASK_CONIC_STOPS: &str = "from var(--tw-mask-conic-position), var(--tw-mask-conic-from-color) var(--tw-mask-conic-from-position), var(--tw-mask-conic-to-color) var(--tw-mask-conic-to-position)";

fn bare_mask_deg(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    if !is_positive_int(value) {
        return None;
    }
    Some(match value {
        "0" => "0deg".to_owned(),
        "1" => "1deg".to_owned(),
        _ => format!("calc(1deg * {value})"),
    })
}

fn neg_bare_mask_deg(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    if !is_positive_int(value) {
        return None;
    }
    Some(match value {
        "0" => "0deg".to_owned(),
        "1" => "-1deg".to_owned(),
        _ => format!("calc(1deg * -{value})"),
    })
}

/// 对应 Tailwind 4.3.5 `A(name, { color, position })` 遮罩色标/位置通用解析器。
fn register_mask_stop(
    reg: &mut UtilityRegistry,
    root: &'static str,
    emit_color: impl Fn(String) -> Vec<AstNode> + Send + Sync + 'static,
    emit_position: impl Fn(String) -> Vec<AstNode> + Send + Sync + 'static,
) {
    reg.functional(root, move |theme, arg| {
        let val = arg.value.as_ref()?;
        match val {
            FunctionalValue::Arbitrary { value, data_type } => {
                let dt = data_type
                    .as_deref()
                    .or_else(|| infer_data_type(value, &["length", "percentage", "color"]));
                match dt {
                    Some("color") => {
                        let c = apply_color_modifier(theme, value, arg.modifier)?;
                        Some(emit_color(c))
                    }
                    Some("percentage") => {
                        if arg.modifier.is_some() {
                            return None;
                        }
                        let num = value.strip_suffix('%')?;
                        is_positive_int(num).then(|| emit_position(value.clone()))
                    }
                    _ => arg.modifier.is_none().then(|| emit_position(value.clone())),
                }
            }
            FunctionalValue::Named { value, .. } => {
                if let Some(c) = as_color(
                    theme,
                    value,
                    arg.modifier,
                    &["--background-color", "--color"],
                ) {
                    return Some(emit_color(c));
                }
                if arg.modifier.is_some() {
                    return None;
                }
                match infer_data_type(value, &["number", "percentage"])? {
                    "number" => {
                        if theme.resolve_var("--spacing").is_none()
                            || !is_valid_spacing_multiplier(value)
                        {
                            return None;
                        }
                        Some(emit_position(format!("--spacing({value})")))
                    }
                    "percentage" => {
                        let num = value.strip_suffix('%')?;
                        is_positive_int(num).then(|| emit_position(value.clone()))
                    }
                    _ => None,
                }
            }
        }
    });
}

fn emit_mask_edges(
    sides: &'static [&'static str],
    stop: &'static str,
    kind: &'static str,
    value: String,
) -> Vec<AstNode> {
    let mut nodes = vec![
        at_root_properties(MASK_BASE_PROPS),
        at_root_properties(MASK_EDGE_PROPS),
        AstNode::decl("mask-image", MASK_IMAGE_VALUE),
        AstNode::decl("mask-composite", "intersect"),
        AstNode::decl("--tw-mask-linear", MASK_EDGES_VALUE),
    ];
    for &side in sides {
        let from_pos = format!("--tw-mask-{side}-from-position");
        let to_pos = format!("--tw-mask-{side}-to-position");
        let from_col = format!("--tw-mask-{side}-from-color");
        let to_col = format!("--tw-mask-{side}-to-color");
        nodes.push(AstNode::decl(
            format!("--tw-mask-{side}"),
            format!(
                "linear-gradient(to {side}, var({from_col}) var({from_pos}), var({to_col}) var({to_pos}))"
            ),
        ));
        nodes.push(at_root_properties(&[
            from_pos.as_str(),
            to_pos.as_str(),
            from_col.as_str(),
            to_col.as_str(),
        ]));
        nodes.push(AstNode::decl(
            format!("--tw-mask-{side}-{stop}-{kind}"),
            value.clone(),
        ));
    }
    nodes
}

pub(super) fn register_mask(reg: &mut UtilityRegistry) {
    // 1. mask / mask-size / mask-position
    reg.functional("mask", |_, arg| {
        if arg.modifier.is_some() {
            return None;
        }
        let Some(FunctionalValue::Arbitrary { value, data_type }) = arg.value.as_ref() else {
            return None;
        };
        let dt = data_type.as_deref().or_else(|| {
            infer_data_type(
                value,
                &[
                    "image",
                    "percentage",
                    "position",
                    "bg-size",
                    "length",
                    "url",
                ],
            )
        });
        let prop = match dt {
            Some("percentage" | "position") => "mask-position",
            Some("bg-size" | "length" | "size") => "mask-size",
            _ => "mask-image",
        };
        Some(vec![AstNode::decl(prop, value.clone())])
    });
    reg.theme_functional(
        "mask-size",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("mask-size", v)]),
    );
    reg.theme_functional(
        "mask-position",
        ThemeFunctionalSpec::simple(&[], |v| vec![AstNode::decl("mask-position", v)]),
    );

    // 2. 边缘遮罩（12 根：x/y/t/r/b/l × from/to）
    for (root, stop, sides) in [
        ("mask-x-from", "from", &["right", "left"][..]),
        ("mask-x-to", "to", &["right", "left"][..]),
        ("mask-y-from", "from", &["top", "bottom"][..]),
        ("mask-y-to", "to", &["top", "bottom"][..]),
        ("mask-t-from", "from", &["top"][..]),
        ("mask-t-to", "to", &["top"][..]),
        ("mask-r-from", "from", &["right"][..]),
        ("mask-r-to", "to", &["right"][..]),
        ("mask-b-from", "from", &["bottom"][..]),
        ("mask-b-to", "to", &["bottom"][..]),
        ("mask-l-from", "from", &["left"][..]),
        ("mask-l-to", "to", &["left"][..]),
    ] {
        register_mask_stop(
            reg,
            root,
            move |c| emit_mask_edges(sides, stop, "color", c),
            move |p| emit_mask_edges(sides, stop, "position", p),
        );
    }

    // 3. 线性遮罩 mask-linear / mask-linear-from / mask-linear-to
    reg.theme_functional(
        "mask-linear",
        ThemeFunctionalSpec {
            theme_keys: &[],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::Disabled,
            handle_bare: Some(bare_mask_deg),
            handle_negative_bare: Some(neg_bare_mask_deg),
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(MASK_BASE_PROPS),
                    at_root_properties(MASK_LINEAR_PROPS),
                    AstNode::decl("mask-image", MASK_IMAGE_VALUE),
                    AstNode::decl("mask-composite", "intersect"),
                    AstNode::decl(
                        "--tw-mask-linear",
                        "linear-gradient(var(--tw-mask-linear-stops, var(--tw-mask-linear-position)))",
                    ),
                    AstNode::decl("--tw-mask-linear-position", v),
                ])
            }),
        },
    );
    for (root, color_prop, pos_prop) in [
        (
            "mask-linear-from",
            "--tw-mask-linear-from-color",
            "--tw-mask-linear-from-position",
        ),
        (
            "mask-linear-to",
            "--tw-mask-linear-to-color",
            "--tw-mask-linear-to-position",
        ),
    ] {
        let build = move |slot: &'static str, v: String| {
            vec![
                at_root_properties(MASK_BASE_PROPS),
                at_root_properties(MASK_LINEAR_PROPS),
                AstNode::decl("mask-image", MASK_IMAGE_VALUE),
                AstNode::decl("mask-composite", "intersect"),
                AstNode::decl("--tw-mask-linear-stops", MASK_LINEAR_STOPS),
                AstNode::decl(
                    "--tw-mask-linear",
                    "linear-gradient(var(--tw-mask-linear-stops))",
                ),
                AstNode::decl(slot, v),
            ]
        };
        register_mask_stop(
            reg,
            root,
            move |c| build(color_prop, c),
            move |p| build(pos_prop, p),
        );
    }

    // 4. 径向遮罩 mask-radial-at / mask-radial / mask-radial-from / mask-radial-to
    reg.theme_functional(
        "mask-radial-at",
        ThemeFunctionalSpec {
            theme_keys: &[],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::Disabled,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| Some(vec![AstNode::decl("--tw-mask-radial-position", v)])),
        },
    );
    reg.theme_functional(
        "mask-radial",
        ThemeFunctionalSpec {
            theme_keys: &[],
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::Disabled,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(MASK_BASE_PROPS),
                    at_root_properties(MASK_RADIAL_PROPS),
                    AstNode::decl("mask-image", MASK_IMAGE_VALUE),
                    AstNode::decl("mask-composite", "intersect"),
                    AstNode::decl(
                        "--tw-mask-radial",
                        "radial-gradient(var(--tw-mask-radial-stops, var(--tw-mask-radial-size)))",
                    ),
                    AstNode::decl("--tw-mask-radial-size", v),
                ])
            }),
        },
    );
    for (root, color_prop, pos_prop) in [
        (
            "mask-radial-from",
            "--tw-mask-radial-from-color",
            "--tw-mask-radial-from-position",
        ),
        (
            "mask-radial-to",
            "--tw-mask-radial-to-color",
            "--tw-mask-radial-to-position",
        ),
    ] {
        let build = move |slot: &'static str, v: String| {
            vec![
                at_root_properties(MASK_BASE_PROPS),
                at_root_properties(MASK_RADIAL_PROPS),
                AstNode::decl("mask-image", MASK_IMAGE_VALUE),
                AstNode::decl("mask-composite", "intersect"),
                AstNode::decl("--tw-mask-radial-stops", MASK_RADIAL_STOPS),
                AstNode::decl(
                    "--tw-mask-radial",
                    "radial-gradient(var(--tw-mask-radial-stops))",
                ),
                AstNode::decl(slot, v),
            ]
        };
        register_mask_stop(
            reg,
            root,
            move |c| build(color_prop, c),
            move |p| build(pos_prop, p),
        );
    }

    // 5. 锥形遮罩 mask-conic / mask-conic-from / mask-conic-to
    reg.theme_functional(
        "mask-conic",
        ThemeFunctionalSpec {
            theme_keys: &[],
            supports_negative: true,
            supports_fractions: false,
            default_value: DefaultPolicy::Disabled,
            handle_bare: Some(bare_mask_deg),
            handle_negative_bare: Some(neg_bare_mask_deg),
            static_values: None,
            handle: Box::new(|_, v, _| {
                Some(vec![
                    at_root_properties(MASK_BASE_PROPS),
                    at_root_properties(MASK_CONIC_PROPS),
                    AstNode::decl("mask-image", MASK_IMAGE_VALUE),
                    AstNode::decl("mask-composite", "intersect"),
                    AstNode::decl(
                        "--tw-mask-conic",
                        "conic-gradient(var(--tw-mask-conic-stops, var(--tw-mask-conic-position)))",
                    ),
                    AstNode::decl("--tw-mask-conic-position", v),
                ])
            }),
        },
    );
    for (root, color_prop, pos_prop) in [
        (
            "mask-conic-from",
            "--tw-mask-conic-from-color",
            "--tw-mask-conic-from-position",
        ),
        (
            "mask-conic-to",
            "--tw-mask-conic-to-color",
            "--tw-mask-conic-to-position",
        ),
    ] {
        let build = move |slot: &'static str, v: String| {
            vec![
                at_root_properties(MASK_BASE_PROPS),
                at_root_properties(MASK_CONIC_PROPS),
                AstNode::decl("mask-image", MASK_IMAGE_VALUE),
                AstNode::decl("mask-composite", "intersect"),
                AstNode::decl("--tw-mask-conic-stops", MASK_CONIC_STOPS),
                AstNode::decl(
                    "--tw-mask-conic",
                    "conic-gradient(var(--tw-mask-conic-stops))",
                ),
                AstNode::decl(slot, v),
            ]
        };
        register_mask_stop(
            reg,
            root,
            move |c| build(color_prop, c),
            move |p| build(pos_prop, p),
        );
    }
}
