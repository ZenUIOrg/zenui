//! ZenUI / shadcn 生态扩展工具类（`tw-animate-css` 与 shadcn `tailwind.css` 实用类）。
//!
//! 仅在 [`crate::DesignSystem::zenui`] 启用，不污染纯上游 Tailwind 4.3.5 对标基线：
//! - `tw-animate-css`：`animate-in`、`animate-out`、`fade-in[-*]`、`fade-out[-*]`、`zoom-in[-*]`、
//!   `zoom-out[-*]`、`spin-in[-*]`、`spin-out[-*]`、`slide-in-from-{top,bottom,left,right,start,end}[-*]`、
//!   `slide-out-to-{top,bottom,left,right,start,end}[-*]`、`fill-mode-{none,forwards,backwards,both}`；
//! - shadcn 实用类：`no-scrollbar`、`shimmer` / `shimmer-*`、`scroll-fade` / `scroll-fade-*`。

use std::sync::OnceLock;

use crate::candidate::{CandidateModifier, UtilityCandidate};
use crate::order::AstNode;

use super::registry::{
    DefaultPolicy, FunctionalValue, RawEmission, ThemeFunctionalSpec, UtilityRegistry,
};
use super::theme_fn::expand_theme_functions_in_ast;
use super::{
    ThemeLookup, apply_color_modifier, is_positive_int, is_valid_spacing_multiplier, negate_calc,
};

const ENTER_PROPS: &[(&str, &str)] = &[
    ("--tw-enter-opacity", "1"),
    ("--tw-enter-scale", "1"),
    ("--tw-enter-rotate", "0deg"),
    ("--tw-enter-translate-x", "0px"),
    ("--tw-enter-translate-y", "0px"),
];

const EXIT_PROPS: &[(&str, &str)] = &[
    ("--tw-exit-opacity", "1"),
    ("--tw-exit-scale", "1"),
    ("--tw-exit-rotate", "0deg"),
    ("--tw-exit-translate-x", "0px"),
    ("--tw-exit-translate-y", "0px"),
];

fn at_root_zenui_props(defs: &[(&str, &str)]) -> AstNode {
    let nodes = defs
        .iter()
        .map(|&(name, init)| AstNode::AtRule {
            name: "@property".to_owned(),
            params: name.to_owned(),
            nodes: vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", init),
            ],
        })
        .collect();
    AstNode::AtRoot { nodes }
}

fn bare_opacity_ratio(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    if !is_valid_spacing_multiplier(value) {
        return None;
    }
    let pct: f64 = value.parse().ok()?;
    Some(format!("{}", pct / 100.0))
}

fn bare_scale_ratio(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    if !is_valid_spacing_multiplier(value) {
        return None;
    }
    let pct: f64 = value.parse().ok()?;
    Some(format!("{}", pct / 100.0))
}

fn bare_deg(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_positive_int(value).then(|| format!("{value}deg"))
}

fn bare_ms(_theme: &ThemeLookup, value: &str, _frac: Option<&str>) -> Option<String> {
    is_positive_int(value).then(|| format!("{value}ms"))
}

fn register_slide_utility(
    reg: &mut UtilityRegistry,
    root: &'static str,
    slot: &'static str,
    negate: bool,
    rtl_negate: bool,
) {
    let default_val = if negate { "-100%" } else { "100%" };
    let rtl_default_val = if negate { "100%" } else { "-100%" };
    reg.functional(root, move |theme, arg| {
        if arg.modifier.is_some()
            && !matches!(
                arg.value,
                Some(FunctionalValue::Named {
                    fraction: Some(_),
                    ..
                })
            )
        {
            return None;
        }
        let css = match arg.value.as_ref() {
            None => default_val.to_owned(),
            Some(FunctionalValue::Arbitrary { value, .. }) => {
                if negate {
                    negate_calc(value)
                } else {
                    value.clone()
                }
            }
            Some(FunctionalValue::Named { value, fraction }) => {
                let raw = if let Some(frac) = fraction {
                    let (a, b) = frac.split_once('/')?;
                    let a_num: f64 = a.parse().ok()?;
                    let b_num: f64 = b.parse().ok()?;
                    if b_num == 0.0 {
                        return None;
                    }
                    format!("calc({a_num} / {b_num} * 100%)")
                } else if value == "full" {
                    "100%".to_owned()
                } else if value == "px" {
                    "1px".to_owned()
                } else if is_valid_spacing_multiplier(value) {
                    let spacing = theme
                        .resolve_var("--spacing")
                        .unwrap_or_else(|| "0.25rem".to_owned());
                    format!("calc({spacing} * {value})")
                } else {
                    return None;
                };
                if negate { negate_calc(&raw) } else { raw }
            }
        };
        let mut nodes = vec![AstNode::decl(slot, css.clone())];
        if rtl_negate {
            let rtl_css = if arg.value.is_none() {
                rtl_default_val.to_owned()
            } else {
                negate_calc(&css)
            };
            nodes.push(AstNode::Rule {
                selector: "&:dir(rtl)".to_owned(),
                nodes: vec![AstNode::decl(slot, rtl_css)],
            });
        }
        Some(nodes)
    });
}

fn compile_zenui_static(name: &str) -> Option<Vec<AstNode>> {
    match name {
        "animate-in" => Some(vec![
            at_root_zenui_props(ENTER_PROPS),
            AstNode::decl("animation-name", "enter"),
            AstNode::decl(
                "animation-duration",
                "var(--tw-animation-duration, var(--tw-duration, 150ms))",
            ),
            AstNode::decl("--tw-enter-opacity", "1"),
            AstNode::decl("--tw-enter-scale", "1"),
            AstNode::decl("--tw-enter-rotate", "0deg"),
            AstNode::decl("--tw-enter-translate-x", "0px"),
            AstNode::decl("--tw-enter-translate-y", "0px"),
        ]),
        "animate-out" => Some(vec![
            at_root_zenui_props(EXIT_PROPS),
            AstNode::decl("animation-name", "exit"),
            AstNode::decl(
                "animation-duration",
                "var(--tw-animation-duration, var(--tw-duration, 150ms))",
            ),
            AstNode::decl("--tw-exit-opacity", "1"),
            AstNode::decl("--tw-exit-scale", "1"),
            AstNode::decl("--tw-exit-rotate", "0deg"),
            AstNode::decl("--tw-exit-translate-x", "0px"),
            AstNode::decl("--tw-exit-translate-y", "0px"),
        ]),
        "fill-mode-none" => Some(vec![AstNode::decl("animation-fill-mode", "none")]),
        "fill-mode-forwards" => Some(vec![AstNode::decl("animation-fill-mode", "forwards")]),
        "fill-mode-backwards" => Some(vec![AstNode::decl("animation-fill-mode", "backwards")]),
        "fill-mode-both" => Some(vec![AstNode::decl("animation-fill-mode", "both")]),
        "no-scrollbar" => Some(vec![AstNode::decl("scrollbar-width", "none")]),
        "shimmer" => Some(vec![
            AstNode::decl(
                "background-image",
                "linear-gradient(var(--shimmer-angle, 110deg), transparent calc(50% - var(--shimmer-spread, 25%)), var(--shimmer-color, color-mix(in srgb, currentColor 20%, transparent)) 50%, transparent calc(50% + var(--shimmer-spread, 25%)))",
            ),
            AstNode::decl("background-repeat", "no-repeat"),
            AstNode::decl("background-size", "200% 100%"),
            AstNode::decl("background-position", "0 0"),
            AstNode::decl(
                "animation",
                "tw-shimmer var(--shimmer-duration, 2s) linear infinite",
            ),
        ]),
        "shimmer-once" => Some(vec![AstNode::decl("animation-iteration-count", "1")]),
        "shimmer-reverse" => Some(vec![AstNode::decl("animation-direction", "reverse")]),
        "shimmer-none" => Some(vec![
            AstNode::decl("animation", "none"),
            AstNode::decl("background-image", "none"),
        ]),
        "scroll-fade" | "scroll-fade-y" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to bottom, transparent 0, #000 var(--scroll-fade-size, 40px), #000 calc(100% - var(--scroll-fade-size, 40px)), transparent 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
        ]),
        "scroll-fade-x" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to right, transparent 0, #000 var(--scroll-fade-size, 40px), #000 calc(100% - var(--scroll-fade-size, 40px)), transparent 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
        ]),
        "scroll-fade-t" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to bottom, transparent 0, #000 var(--scroll-fade-t-size, var(--scroll-fade-size, 40px)), #000 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
        ]),
        "scroll-fade-b" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to bottom, #000 0, #000 calc(100% - var(--scroll-fade-b-size, var(--scroll-fade-size, 40px))), transparent 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
        ]),
        "scroll-fade-l" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to right, transparent 0, #000 var(--scroll-fade-s-size, var(--scroll-fade-size, 40px)), #000 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
        ]),
        "scroll-fade-r" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to right, #000 0, #000 calc(100% - var(--scroll-fade-e-size, var(--scroll-fade-size, 40px))), transparent 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
        ]),
        "scroll-fade-s" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to right, transparent 0, #000 var(--scroll-fade-s-size, var(--scroll-fade-size, 40px)), #000 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
            AstNode::Rule {
                selector: "&:dir(rtl)".to_owned(),
                nodes: vec![AstNode::decl(
                    "mask-image",
                    "linear-gradient(to left, transparent 0, #000 var(--scroll-fade-s-size, var(--scroll-fade-size, 40px)), #000 100%)",
                )],
            },
        ]),
        "scroll-fade-e" => Some(vec![
            AstNode::decl(
                "mask-image",
                "linear-gradient(to right, #000 0, #000 calc(100% - var(--scroll-fade-e-size, var(--scroll-fade-size, 40px))), transparent 100%)",
            ),
            AstNode::decl("mask-repeat", "no-repeat"),
            AstNode::Rule {
                selector: "&:dir(rtl)".to_owned(),
                nodes: vec![AstNode::decl(
                    "mask-image",
                    "linear-gradient(to left, #000 0, #000 calc(100% - var(--scroll-fade-e-size, var(--scroll-fade-size, 40px))), transparent 100%)",
                )],
            },
        ]),
        "scroll-fade-none" => Some(vec![AstNode::decl("mask-image", "none")]),
        _ => None,
    }
}

fn zenui_extension_registry() -> &'static UtilityRegistry {
    static REG: OnceLock<UtilityRegistry> = OnceLock::new();
    REG.get_or_init(|| {
        let mut reg = UtilityRegistry::new();

        // fade-in / fade-out
        for (root, slot) in [
            ("fade-in", "--tw-enter-opacity"),
            ("fade-out", "--tw-exit-opacity"),
        ] {
            reg.theme_functional(
                root,
                ThemeFunctionalSpec {
                    theme_keys: &["--opacity"],
                    supports_negative: false,
                    supports_fractions: false,
                    default_value: DefaultPolicy::Static("0"),
                    handle_bare: Some(bare_opacity_ratio),
                    handle_negative_bare: None,
                    static_values: None,
                    handle: Box::new(move |_, v, _| Some(vec![AstNode::decl(slot, v)])),
                },
            );
        }

        // zoom-in / zoom-out
        for (root, slot) in [
            ("zoom-in", "--tw-enter-scale"),
            ("zoom-out", "--tw-exit-scale"),
        ] {
            reg.theme_functional(
                root,
                ThemeFunctionalSpec {
                    theme_keys: &["--scale"],
                    supports_negative: false,
                    supports_fractions: false,
                    default_value: DefaultPolicy::Static("0"),
                    handle_bare: Some(bare_scale_ratio),
                    handle_negative_bare: None,
                    static_values: None,
                    handle: Box::new(move |_, v, _| Some(vec![AstNode::decl(slot, v)])),
                },
            );
        }

        // spin-in / spin-out
        for (root, slot) in [
            ("spin-in", "--tw-enter-rotate"),
            ("spin-out", "--tw-exit-rotate"),
        ] {
            reg.theme_functional(
                root,
                ThemeFunctionalSpec {
                    theme_keys: &["--rotate"],
                    supports_negative: true,
                    supports_fractions: false,
                    default_value: DefaultPolicy::Static("30deg"),
                    handle_bare: Some(bare_deg),
                    handle_negative_bare: None,
                    static_values: None,
                    handle: Box::new(move |_, v, _| Some(vec![AstNode::decl(slot, v)])),
                },
            );
        }

        // slide-in-from-* / slide-out-to-*
        register_slide_utility(
            &mut reg,
            "slide-in-from-top",
            "--tw-enter-translate-y",
            true,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-in-from-bottom",
            "--tw-enter-translate-y",
            false,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-in-from-left",
            "--tw-enter-translate-x",
            true,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-in-from-right",
            "--tw-enter-translate-x",
            false,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-in-from-start",
            "--tw-enter-translate-x",
            true,
            true,
        );
        register_slide_utility(
            &mut reg,
            "slide-in-from-end",
            "--tw-enter-translate-x",
            false,
            true,
        );

        register_slide_utility(
            &mut reg,
            "slide-out-to-top",
            "--tw-exit-translate-y",
            true,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-out-to-bottom",
            "--tw-exit-translate-y",
            false,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-out-to-left",
            "--tw-exit-translate-x",
            true,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-out-to-right",
            "--tw-exit-translate-x",
            false,
            false,
        );
        register_slide_utility(
            &mut reg,
            "slide-out-to-start",
            "--tw-exit-translate-x",
            true,
            true,
        );
        register_slide_utility(
            &mut reg,
            "slide-out-to-end",
            "--tw-exit-translate-x",
            false,
            true,
        );

        // shimmer-* & scroll-fade-* functional utilities
        reg.theme_functional(
            "shimmer-duration",
            ThemeFunctionalSpec {
                theme_keys: &[],
                supports_negative: false,
                supports_fractions: false,
                default_value: DefaultPolicy::Disabled,
                handle_bare: Some(bare_ms),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(|_, v, _| Some(vec![AstNode::decl("--shimmer-duration", v)])),
            },
        );
        reg.theme_functional(
            "shimmer-angle",
            ThemeFunctionalSpec {
                theme_keys: &[],
                supports_negative: true,
                supports_fractions: false,
                default_value: DefaultPolicy::Disabled,
                handle_bare: Some(bare_deg),
                handle_negative_bare: None,
                static_values: None,
                handle: Box::new(|_, v, _| Some(vec![AstNode::decl("--shimmer-angle", v)])),
            },
        );
        reg.functional("shimmer-color", |theme, arg| {
            let val = arg.value.as_ref()?;
            let raw = match val {
                FunctionalValue::Arbitrary { value, .. } => value.clone(),
                FunctionalValue::Named { value, .. } => theme.resolve_prefix("--color", value)?,
            };
            let resolved = apply_color_modifier(theme, &raw, arg.modifier)?;
            Some(vec![AstNode::decl("--shimmer-color", resolved)])
        });
        for (root, var_name) in [
            ("shimmer-spread", "--shimmer-spread"),
            ("scroll-fade", "--scroll-fade-size"),
            ("scroll-fade-t", "--scroll-fade-t-size"),
            ("scroll-fade-b", "--scroll-fade-b-size"),
            ("scroll-fade-s", "--scroll-fade-s-size"),
            ("scroll-fade-e", "--scroll-fade-e-size"),
        ] {
            reg.spacing(root, &["--spacing"], false, false, None, move |v| {
                vec![AstNode::decl(var_name, v)]
            });
        }

        reg
    })
}

/// 编译 ZenUI / shadcn 生态扩展工具类（仅当基础 Tailwind 4.3.5 注册表未命中时调用）。
pub(super) fn compile_zenui_extension_emissions(
    theme: &ThemeLookup,
    utility: &UtilityCandidate,
) -> Vec<RawEmission> {
    let UtilityCandidate::Utility {
        negative,
        full,
        stem,
        modifier,
    } = utility
    else {
        return Vec::new();
    };
    let mut emissions = Vec::new();
    let raw_full: std::borrow::Cow<'_, str> = if *negative {
        std::borrow::Cow::Owned(format!("-{full}"))
    } else {
        std::borrow::Cow::Borrowed(full.as_str())
    };
    if !raw_full.contains('[')
        && modifier.is_none()
        && let Some(mut nodes) = compile_zenui_static(raw_full.as_ref())
        && expand_theme_functions_in_ast(theme, &mut nodes).is_some()
    {
        emissions.push(RawEmission {
            root: raw_full.as_ref().to_owned(),
            nodes,
        });
    }
    let reg = zenui_extension_registry();
    let base_part: std::borrow::Cow<'_, str> = if *negative {
        std::borrow::Cow::Owned(format!("-{stem}"))
    } else {
        std::borrow::Cow::Borrowed(stem.as_str())
    };
    super::registry::collect_functional_emissions(
        reg,
        theme,
        base_part.as_ref(),
        modifier,
        &mut emissions,
    );
    emissions
}

#[allow(dead_code)]
fn _check_modifier_type(_: &Option<CandidateModifier>) {}
