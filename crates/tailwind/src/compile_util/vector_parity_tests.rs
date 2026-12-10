//! 全注册表离线差分门禁测试：直接对照 `data/utility-parity-vectors.tsv`（3,638 条由钉住
//! `tailwindcss@4.3.5` 求值生成的真值向量），覆盖：
//! 1. 全量 890 静态工具（889 纯静态 + `container`）；
//! 2. 全量 315 功能键（245 正根 + 70 负根）注册表完整性与多形态编译；
//! 3. 全量 6 个 `--default-*` 主题键在 4 套主题下的行为与 50+ 裸主题功能根；
//! 4. 全量 `--tw-sort` 与静/动重叠键的 `get_class_order`；
//! 5. 多发射跨候选交错序列 `compile_candidates`；
//! 6. `CapabilityMatrix::CURRENT` 闭环断言（1,201 键无一静默落成 `Ok(None)`）。

use zenui_style::cascade::CapabilityMatrix;

use crate::order::{AstNode, PropertySort};
use crate::tables::{static_utilities, utility_parity_vectors};
use crate::utility::{CompiledEmission, DesignSystem, OrderedEmission};

use super::registry::registered_functional_keys;

const MINIMAL_THEME: &[(&str, &str)] = &[("--spacing", "0.25rem")];

const OVERRIDE_THEME: &[(&str, &str)] = &[
    ("--default-border-width", "3px"),
    ("--default-outline-width", "3px"),
    ("--default-ring-width", "3px"),
    ("--default-ring-color", "#123456"),
    (
        "--default-transition-timing-function",
        "cubic-bezier(0.1, 0.2, 0.3, 0.4)",
    ),
    ("--default-transition-duration", "250ms"),
    ("--translate-x-4", "3rem"),
    ("--color-solid", "#ff00ff"),
    ("--padding-px", "5px"),
    ("--size-auto", "42px"),
    ("--width-auto", "99px"),
    ("--border-width-2", "7px"),
    ("--color-2", "#222222"),
    ("--color-sm", "#abcdef"),
    ("--color-brand", "#336699"),
    ("--breakpoint-tablet", "50rem"),
    ("--shadow", "0 2px 4px red"),
    ("--inset-shadow", "0 2px 4px red"),
    ("--inset-shadow-custom", "0 1px 2px blue"),
    ("--text-shadow", "0 1px 2px black"),
    ("--text-shadow-custom", "0 2px 3px green"),
    ("--drop-shadow", "0 1px 2px rgba(0, 0, 0, 0.5)"),
    ("--blur", "6px"),
    ("--backdrop-blur", "10px"),
    ("--opacity", "0.42"),
    ("--z-index", "77"),
    ("--order", "5"),
    ("--aspect", "2 / 1"),
    ("--transform-origin", "10% 20%"),
    ("--perspective-origin", "30% 40%"),
    ("--perspective", "500px"),
    ("--cursor", "crosshair"),
    ("--animate", "pulse 2s infinite"),
    ("--tracking", "0.12em"),
    ("--outline-offset", "5px"),
    ("--text-underline-offset", "4px"),
    ("--ease", "ease-in"),
    ("--transition-delay", "120ms"),
    ("--content", "\"hello\""),
    ("--line-clamp", "3"),
    ("--grid-template-columns", "1fr 2fr"),
    ("--grid-template-rows", "auto 1fr"),
    ("--grid-auto-columns", "100px"),
    ("--grid-auto-rows", "50px"),
    ("--grid-column", "1 / 3"),
    ("--grid-column-start", "2"),
    ("--grid-column-end", "4"),
    ("--grid-row", "1 / 2"),
    ("--grid-row-start", "1"),
    ("--grid-row-end", "3"),
    ("--columns", "4"),
    ("--list-style-type", "square"),
    ("--list-style-image", "url(x.png)"),
    ("--object-position", "left top"),
    ("--radius", "6px"),
    ("--scale", "120%"),
    ("--skew", "15deg"),
    ("--rotate", "30deg"),
    ("--brightness", "80%"),
    ("--contrast", "90%"),
    ("--hue-rotate", "45deg"),
    ("--saturate", "110%"),
    ("--backdrop-brightness", "85%"),
    ("--backdrop-contrast", "95%"),
    ("--backdrop-hue-rotate", "60deg"),
    ("--backdrop-saturate", "130%"),
    ("--backdrop-opacity", "0.6"),
    ("--opacity-half", "0.5"),
    ("--background-image-hero", "url(hero.png)"),
    ("--gradient-color-stop-positions-mid", "45%"),
    ("--stroke-width-thick", "4"),
    ("--text-decoration-thickness-thick", "3px"),
    ("--ring-width-thick", "5px"),
    ("--ring-offset-width-thick", "6px"),
    ("--outline-width-thick", "4px"),
    ("--divide-width-thick", "4px"),
    ("--transition-property-custom", "width, height"),
    ("--transition-duration-fast", "80ms"),
    ("--leading-custom", "1.8"),
    ("--font-display", "\"Display\", sans-serif"),
    ("--font-display--font-feature-settings", "\"ss01\""),
    ("--font-display--font-variation-settings", "\"opsz\" 32"),
    ("--text-hero", "4rem"),
    ("--text-hero--line-height", "1.1"),
    ("--text-hero--letter-spacing", "-0.02em"),
    ("--text-hero--font-weight", "700"),
    ("--spacing-custom", "13px"),
    ("--border-spacing-custom", "9px"),
    ("--scroll-margin-custom", "11px"),
    ("--scroll-padding-custom", "12px"),
    ("--text-indent-custom", "14px"),
    ("--width-custom", "200px"),
    ("--height-custom", "150px"),
    ("--size-custom", "88px"),
    ("--margin-custom", "7px"),
    ("--padding-custom", "8px"),
    ("--inset-custom", "9px"),
    ("--gap-custom", "10px"),
    ("--space-custom", "11px"),
    ("--flex-basis-custom", "120px"),
    ("--translate-custom", "15px"),
    ("--max-width-custom", "333px"),
    ("--min-width-custom", "44px"),
    ("--min-height-custom", "55px"),
    ("--max-height-custom", "66px"),
];

const INLINE_THEME: &[(&str, &str)] = &[
    ("--default-transition-timing-function", "linear"),
    ("--default-transition-duration", "200ms"),
    ("--spacing", "0.5rem"),
    ("--color-brand", "#336699"),
    ("--shadow", "0 2px 4px red"),
];

fn make_theme_ds(theme: &str) -> DesignSystem {
    match theme {
        "default" => DesignSystem::new(),
        "minimal" => DesignSystem::with_theme(MINIMAL_THEME),
        "overrides" => DesignSystem::with_theme_overrides(OVERRIDE_THEME),
        "inline-theme" => DesignSystem::with_theme_inline_overrides(INLINE_THEME),
        other => panic!("unknown parity test theme `{other}`"),
    }
}

fn format_nodes(nodes: &[AstNode]) -> String {
    let mut parts = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } => {
                if *important {
                    parts.push(format!("{property}:{val} !important"));
                } else {
                    parts.push(format!("{property}:{val}"));
                }
            }
            AstNode::Declaration { value: None, .. } => {}
            AstNode::Rule { selector, nodes } => {
                parts.push(format!("rule({selector}){{{}}}", format_nodes(nodes)));
            }
            AstNode::AtRule {
                name,
                params,
                nodes,
            } => {
                let head = if params.is_empty() {
                    name.clone()
                } else {
                    format!("{name} {params}")
                };
                parts.push(format!("at({head}){{{}}}", format_nodes(nodes)));
            }
            AstNode::AtRoot { nodes } => {
                let props: Vec<&str> = nodes
                    .iter()
                    .map(|child| match child {
                        AstNode::AtRule { name, params, .. } if name == "@property" => {
                            params.as_str()
                        }
                        other => panic!("unexpected non-@property AtRoot node: {other:?}"),
                    })
                    .collect();
                parts.push(format!("at-root({})", props.join(",")));
            }
        }
    }
    parts.join(";")
}

fn format_sort(sort: &PropertySort) -> String {
    let order = sort
        .order
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!("order={order};count={}", sort.count)
}

fn format_emissions(emissions: &[CompiledEmission]) -> String {
    if emissions.is_empty() {
        return "NONE".to_owned();
    }
    emissions
        .iter()
        .map(|em| {
            format!(
                "{}|{}",
                format_sort(&em.property_sort),
                format_nodes(&em.nodes)
            )
        })
        .collect::<Vec<_>>()
        .join(" || ")
}

fn format_ordered_emissions(ordered: &[OrderedEmission], include_ast: bool) -> String {
    if ordered.is_empty() {
        return "NONE".to_owned();
    }
    ordered
        .iter()
        .map(|em| {
            let sort = format_sort(&em.sort_key.properties);
            if include_ast {
                format!("{}@{sort}|{}", em.raw, format_nodes(&em.nodes))
            } else {
                format!("{}@{sort}", em.raw)
            }
        })
        .collect::<Vec<_>>()
        .join(" || ")
}

#[test]
fn registry_covers_all_1201_tailwind_4_3_5_keys() {
    assert_eq!(static_utilities::len(), 889);
    let functional = registered_functional_keys();
    assert_eq!(
        functional.len(),
        315,
        "Tailwind 4.3.5 应注册全部 315 个功能键（245 正根 + 70 负根）"
    );
    let pos_count = functional.iter().filter(|k| !k.starts_with('-')).count();
    let neg_count = functional.iter().filter(|k| k.starts_with('-')).count();
    assert_eq!(pos_count, 245);
    assert_eq!(neg_count, 70);
}

#[test]
fn all_3638_tailwind_4_3_5_utility_parity_vectors_match_zero_diff() {
    let vectors = utility_parity_vectors::all();
    assert!(
        vectors.len() >= 3600,
        "unexpected vector count: {}",
        vectors.len()
    );

    let mut default_ds = make_theme_ds("default");
    let mut minimal_ds = make_theme_ds("minimal");
    let mut overrides_ds = make_theme_ds("overrides");
    let mut inline_ds = make_theme_ds("inline-theme");

    let mut failures = Vec::new();
    for vec in vectors {
        let ds = match vec.theme {
            "default" => &mut default_ds,
            "minimal" => &mut minimal_ds,
            "overrides" => &mut overrides_ds,
            "inline-theme" => &mut inline_ds,
            other => panic!("unknown theme `{other}`"),
        };
        let actual = match vec.scope {
            "static" | "functional" | "theme" => match ds.compile_candidate(vec.input) {
                Some(compiled) => format_emissions(&compiled.emissions),
                None => "NONE".to_owned(),
            },
            "order" => {
                let classes: Vec<&str> = vec.input.split(' ').collect();
                // 每条排序向量在独立设计系统上求值以隔离变体名次缓存。
                let mut fresh = make_theme_ds(vec.theme);
                fresh
                    .get_class_order(&classes)
                    .into_iter()
                    .map(|(cls, rank)| match rank {
                        Some(r) => format!("{cls}={r}"),
                        None => format!("{cls}=null"),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            }
            "compile-seq" | "compile-seq-sort" => {
                let classes: Vec<&str> = vec.input.split(' ').collect();
                let mut fresh = make_theme_ds(vec.theme);
                let ordered = fresh.compile_candidates(&classes);
                format_ordered_emissions(&ordered, vec.scope == "compile-seq")
            }
            other => panic!("unknown vector scope `{other}`"),
        };
        if actual != vec.expected {
            failures.push(format!(
                "[{} / {}] `{}`:\n  expected: {}\n  actual:   {}",
                vec.scope, vec.theme, vec.input, vec.expected, actual
            ));
            if failures.len() >= 25 {
                break;
            }
        }
    }
    assert!(
        failures.is_empty(),
        "Tailwind 4.3.5 utility parity mismatches (showing first {}):\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

#[test]
fn current_capability_matrix_never_silently_drops_valid_tailwind_utilities() {
    let vectors = utility_parity_vectors::all();
    let mut ds = DesignSystem::new();
    let mut silent_drops = Vec::new();
    for vec in vectors {
        if vec.theme != "default"
            || !matches!(vec.scope, "static" | "functional")
            || vec.expected == "NONE"
        {
            continue;
        }
        match ds.compile_checked(vec.input, CapabilityMatrix::CURRENT) {
            Ok(Some(_)) | Err(_) => {}
            Ok(None) => silent_drops.push(vec.input),
        }
    }
    assert!(
        silent_drops.is_empty(),
        "合法 Tailwind 4.3.5 工具在 CURRENT 门禁下不得静默返回 Ok(None)：{silent_drops:?}"
    );
}
