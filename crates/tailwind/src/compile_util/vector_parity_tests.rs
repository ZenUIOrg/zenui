//! 全注册表离线差分门禁测试：直接对照 `data/utility-parity-vectors.tsv`（3,747 条由钉住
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
    ("--shadow-unmatched", "0 2px ) red"),
    ("--shadow-unmatched-bare", "0 1px 2px )"),
    ("--shadow-unmatched-word", "0 2px foo) red"),
    ("--breakpoint-eq-zeta", "40rem"),
    ("--breakpoint-eq-alpha", "40rem"),
    ("--breakpoint-eq-beta", "40.0rem"),
];

const INLINE_THEME: &[(&str, &str)] = &[
    ("--default-transition-timing-function", "linear"),
    ("--default-transition-duration", "200ms"),
    ("--spacing", "0.5rem"),
    ("--color-brand", "#336699"),
    ("--shadow", "0 2px 4px red"),
];

const VAR_THEME: &[(&str, &str)] = &[
    ("--breakpoint-foo", "var(--bar)"),
    ("--breakpoint-empty", ""),
    ("--container-foo", "var(--bar)"),
    ("--container-empty", ""),
    ("--breakpoint-1_5", "30rem"),
    ("--container-2_5xl", "45rem"),
];

fn make_theme_ds(theme: &str) -> DesignSystem {
    match theme {
        "default" => DesignSystem::new(),
        "minimal" => DesignSystem::with_theme(MINIMAL_THEME),
        "overrides" => DesignSystem::with_theme_overrides(OVERRIDE_THEME),
        "inline-theme" => DesignSystem::with_theme_inline_overrides(INLINE_THEME),
        "var-theme" => DesignSystem::with_theme_overrides(VAR_THEME),
        other => panic!("unknown parity test theme `{other}`"),
    }
}

fn format_at_property(params: &str, nodes: &[AstNode]) -> String {
    let mut by_prop: std::collections::BTreeMap<&str, String> = std::collections::BTreeMap::new();
    for node in nodes {
        if let AstNode::Declaration {
            property,
            value: Some(val),
            important,
        } = node
        {
            let entry = if *important {
                format!("{property}:{val} !important")
            } else {
                format!("{property}:{val}")
            };
            by_prop.insert(property.as_str(), entry);
        }
    }
    let mut ordered = Vec::with_capacity(by_prop.len());
    for key in ["syntax", "inherits", "initial-value"] {
        if let Some(v) = by_prop.remove(key) {
            ordered.push(v);
        }
    }
    for (_, rest) in by_prop {
        ordered.push(rest);
    }
    format!("{params}{{{}}}", ordered.join(";"))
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
                let props: Vec<String> = nodes
                    .iter()
                    .map(|child| match child {
                        AstNode::AtRule {
                            name,
                            params,
                            nodes,
                        } if name == "@property" => format_at_property(params, nodes),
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
    use std::collections::BTreeSet;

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

    let mut static_set: BTreeSet<&str> = static_utilities::names().collect();
    assert!(
        static_set.insert("container"),
        "主题依赖静态工具 `container` 应独立于 889 条纯静态表"
    );
    assert_eq!(static_set.len(), 890);

    let functional_set: BTreeSet<&str> = functional.iter().copied().collect();
    assert_eq!(functional_set.len(), 315);

    let overlap: Vec<&str> = static_set.intersection(&functional_set).copied().collect();
    assert_eq!(
        overlap,
        vec!["block", "flex", "inline", "max-w-screen"],
        "Tailwind 4.3.5 静态与功能键的精确重叠集应为 4 项"
    );
    assert_eq!(
        static_set.union(&functional_set).count(),
        1201,
        "静态 890 + 功能 315 - 重叠 4 = 1201 唯一键"
    );
}

const EXPECTED_VECTOR_COUNT: usize = 3747;

#[test]
fn all_3747_tailwind_4_3_5_utility_parity_vectors_match_zero_diff() {
    let vectors = utility_parity_vectors::all();
    assert_eq!(
        vectors.len(),
        EXPECTED_VECTOR_COUNT,
        "utility-parity-vectors.tsv count must match EXPECTED_VECTOR_COUNT"
    );

    let mut default_ds = make_theme_ds("default");
    let mut minimal_ds = make_theme_ds("minimal");
    let mut overrides_ds = make_theme_ds("overrides");
    let mut inline_ds = make_theme_ds("inline-theme");
    let mut var_ds = make_theme_ds("var-theme");

    let mut failures = Vec::new();
    for vec in vectors {
        let ds = match vec.theme {
            "default" => &mut default_ds,
            "minimal" => &mut minimal_ds,
            "overrides" => &mut overrides_ds,
            "inline-theme" => &mut inline_ds,
            "var-theme" => &mut var_ds,
            other => panic!("unknown theme `{other}`"),
        };
        let actual = match vec.scope {
            "static" | "functional" | "theme" => match ds.compile_candidate(vec.input) {
                Some(compiled) => format_emissions(compiled.emissions()),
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

#[test]
fn variant_rtl_short_circuit_paren_shorthand_before_after_and_js_whitespace_match_tailwind() {
    // 1. 右→左变体短路：非法变体左侧未达变体不污染 `get_variant_order()`，右侧合法变体按序入缓存。
    let mut ds_left_skip = DesignSystem::new();
    assert!(
        ds_left_skip
            .parse_candidate("hover:not-a-var:p-4")
            .is_none()
    );
    assert!(ds_left_skip.get_variant_order().1.is_empty());

    let mut ds_right_cache = DesignSystem::new();
    assert!(
        ds_right_cache
            .parse_candidate("not-a-var:hover:p-4")
            .is_none()
    );
    assert_eq!(ds_right_cache.get_variant_order().1.len(), 1);

    // 2. 变体圆括号变量简写与 `data-*`/`aria-*` 属性选择器 `We()` 编译校验。
    let mut ds = DesignSystem::new();
    assert!(ds.compile_candidate("supports-(--foo):p-4").is_some());
    assert!(ds.compile_candidate("not-supports-(--foo):p-4").is_some());
    assert!(ds.compile_candidate("nth-(--foo):p-4").is_some());
    assert!(
        ds.compile_checked("supports-(--foo):p-4", CapabilityMatrix::CURRENT)
            .is_err(),
        "`supports-(--foo):p-4` must stay fail-closed in CURRENT"
    );
    for attr_uncompilable in [
        "data-(--foo):p-4",
        "aria-(--foo):p-4",
        "data-[var(--foo)]:p-4",
        "aria-[var(--foo)]:p-4",
    ] {
        let mut attr_ds = DesignSystem::new();
        assert!(
            attr_ds.parse_candidate(attr_uncompilable).is_some(),
            "`{attr_uncompilable}` parses as a candidate"
        );
        assert!(
            attr_ds.compile_candidate(attr_uncompilable).is_none(),
            "`{attr_uncompilable}` must return None during compile via We() attribute validation"
        );
    }

    // 3. `before:`/`after:` 补齐 `AtRoot(@property --tw-content)` 与非 important `content: var(--tw-content)`。
    let before_p4 = ds.compile_candidate("before:p-4").unwrap();
    let before_p4_fmt = format_nodes(&before_p4.emissions()[0].nodes);
    assert!(before_p4_fmt.contains(
        r#"at-root(--tw-content{syntax:"*";inherits:false;initial-value:""});content:var(--tw-content);"#
    ));
    let before_p4_imp = ds.compile_candidate("before:p-4!").unwrap();
    let before_p4_imp_fmt = format_nodes(&before_p4_imp.emissions()[0].nodes);
    assert!(before_p4_imp_fmt.contains(
        r#"at-root(--tw-content{syntax:"*";inherits:false;initial-value:""});content:var(--tw-content);padding:calc(var(--spacing) * 4) !important"#
    ));
    let before_content = ds.compile_candidate(r#"before:content-["x"]"#).unwrap();
    let before_content_fmt = format_nodes(&before_content.emissions()[0].nodes);
    assert_eq!(
        before_content_fmt,
        r#"at-root(--tw-content{syntax:"*";inherits:false;initial-value:""});--tw-content:"x";content:var(--tw-content)"#
    );
    let before_content_imp = ds.compile_candidate(r#"before:content-["x"]!"#).unwrap();
    let before_content_imp_fmt = format_nodes(&before_content_imp.emissions()[0].nodes);
    assert_eq!(
        before_content_imp_fmt,
        r#"at-root(--tw-content{syntax:"*";inherits:false;initial-value:""});content:var(--tw-content);--tw-content:"x" !important;content:var(--tw-content) !important"#
    );

    // 4. 全仓 ECMAScript `StrWhiteSpace`（含 U+00A0 NBSP）与 Tailwind 4.3.5 一致。
    assert!(ds.compile_candidate("p-[\u{00A0}]").is_none());
    assert!(ds.compile_candidate("[\u{00A0}]:p-4").is_none());
    assert!(ds.compile_candidate("data-[\u{00A0}]:p-4").is_none());
    assert!(ds.compile_candidate("group-hover/[\u{00A0}]:p-4").is_none());
    assert!(
        crate::utility_capability_slots::starts_with_supports_fn_or_paren(
            "not\u{00A0}(display:flex)"
        )
    );
    assert!(
        crate::utility_capability_slots::starts_with_supports_fn_or_paren("selector\u{00A0}(.a)")
    );
    assert!(
        ds.compile_candidate("aspect-[16\u{00A0}/\u{00A0}9]")
            .is_some()
    );
    let nbsp_bg = ds
        .compile_candidate("bg-red-500/[\u{00A0}0.5\u{00A0}]")
        .unwrap();
    assert_eq!(
        format_nodes(&nbsp_bg.emissions()[0].nodes),
        "background-color:color-mix(in oklab, var(--color-red-500) 50%, transparent)"
    );
    let nbsp_alpha = ds
        .compile_candidate("bg-[--alpha(var(--c)\u{00A0}/\u{00A0}0.5)]")
        .unwrap();
    assert_eq!(
        format_nodes(&nbsp_alpha.emissions()[0].nodes),
        "background-color:color-mix(in oklab, var(--c) 50%, transparent)"
    );
}

#[test]
fn variant_parse_vs_compile_phase_and_compounds_with_lock_class_order() {
    // 1. 解析期通过并缓存 `[.a]`、仅在编译期拒绝：顺序必为 `[None, Some(1), Some(0)]`。
    for cached_then_rejected in [
        "[.a]:data-a.b:p-4",
        "[.a]:aria-a.b:p-4",
        "[.a]:nth-odd:p-4",
        "[.a]:nth-01:p-4",
        "[.a]:data-open/foo:p-4",
        "[.a]:nth-2/foo:p-4",
        "[.a]:supports-[display:flex]/foo:p-4",
        "[.a]:supports-grid/foo:p-4",
        "[.a]:min-md/foo:p-4",
        "[.a]:max-md/foo:p-4",
        "[.a]:data:p-4",
        "[.a]:aria:p-4",
        "[.a]:nth:p-4",
        "[.a]:@:p-4",
        "[.a]:@min:p-4",
        "[.a]:@max:p-4",
        "[.a]:@min-:p-4",
        "[.a]:supports:p-4",
        "[.a]:group-[>div]:p-4",
        "[.a]:group-not-md:p-4",
        "[.a]:foo)",
        "[.a]:p-[10px]]",
        "[.a]:[color:red",
        "[.a]:p-4)",
        "[.a]:p-[{a}]",
    ] {
        let mut ds = DesignSystem::new();
        let order: Vec<Option<usize>> = ds
            .get_class_order(&[cached_then_rejected, "[&:is(.a)]:p-4", "[.a]:p-4"])
            .into_iter()
            .map(|(_, o)| o)
            .collect();
        assert_eq!(
            order,
            vec![None, Some(1), Some(0)],
            "`{cached_then_rejected}` must cache `[.a]` during RTL parse before compile rejection"
        );
        assert!(
            ds.compile_candidate(cached_then_rejected).is_none(),
            "`{cached_then_rejected}` must fail compilation"
        );
    }

    // 2. 解析期按 `compoundsWith` 或单变体括号平衡短路、不缓存 `[.a]`：顺序必为 `[None, Some(0), Some(1)]`。
    for parse_short_circuited in [
        "[.a]:group-md:p-4",
        "[.a]:group-before:p-4",
        "[.a]:group-supports-grid:p-4",
        "[.a]:group-*:p-4",
        "[.a]:not-before:p-4",
        "[.a]:not-starting:p-4",
        "[.a]:group-[@media(a)]:p-4",
        "[.a]:not-[&::before]:p-4",
        "[.a]:not-[@layer_a]:p-4",
        "[.a]:hover):p-4",
        "[.a]:foo:bar)",
    ] {
        let mut ds = DesignSystem::new();
        let order: Vec<Option<usize>> = ds
            .get_class_order(&[parse_short_circuited, "[&:is(.a)]:p-4", "[.a]:p-4"])
            .into_iter()
            .map(|(_, o)| o)
            .collect();
        assert_eq!(
            order,
            vec![None, Some(0), Some(1)],
            "`{parse_short_circuited}` must short-circuit during RTL parse before caching `[.a]`"
        );
        assert!(
            ds.compile_candidate(parse_short_circuited).is_none(),
            "`{parse_short_circuited}` must fail compilation"
        );
    }

    // 3. 合法正向对照与自定义断点 `compoundsWith`（`group-3xl` 解析期拒绝、`not-3xl` 正常编译）。
    let mut ds = DesignSystem::with_theme_overrides(&[("--breakpoint-3xl", "120rem")]);
    assert!(ds.compile_candidate("nth-0:p-4").is_some());
    assert!(ds.compile_candidate("@md/[card]:p-4").is_some());
    assert!(ds.parse_variant("group-3xl").is_none());
    assert!(ds.compile_candidate("not-3xl:p-4").is_some());
    assert!(ds.compile_candidate("not-[@mediax]:p-4").is_none());
}

#[test]
fn fi_ci_lr_qe_and_not_comma_at_rule_parity_with_tailwind_4_3_5() {
    // 1. 空主体或含空白主体先 RTL 缓存变体再失败；含空变体或前导空白则不缓存 `[.a]`。
    for caches_a in [
        "[.a]:",
        "[.a]:hover:",
        "[.a]: ",
        "[.a]:p-4 ",
        "[.a]:\tp-4",
        "[.a]:!",
        "[.a]:!!",
    ] {
        let mut ds = DesignSystem::new();
        let order: Vec<Option<usize>> = ds
            .get_class_order(&[caches_a, "[&:is(.a)]:p-4", "[.a]:p-4"])
            .into_iter()
            .map(|(_, o)| o)
            .collect();
        assert_eq!(
            order,
            vec![None, Some(1), Some(0)],
            "`{caches_a}` must cache `[.a]` before rejecting empty/whitespace base utility"
        );
    }
    for skips_a in ["[.a]:bad:", "[.a]::p-4", " [.a]:p-4", ":p-4"] {
        let mut ds = DesignSystem::new();
        let order: Vec<Option<usize>> = ds
            .get_class_order(&[skips_a, "[&:is(.a)]:p-4", "[.a]:p-4"])
            .into_iter()
            .map(|(_, o)| o)
            .collect();
        assert_eq!(
            order,
            vec![None, Some(0), Some(1)],
            "`{skips_a}` must not cache `[.a]`"
        );
    }

    // 2. 复合变体先递归缓存内层再校验外层 modifier（`not`/`has`/`in` 仅透传非空 modifier）。
    for caches_x in [
        "group-[.x]/bad$mod:p-4",
        "group-[.x]/bad):p-4",
        "group-[.x]/bad]:p-4",
        "group-[.x]/:p-4",
        "group-[.x]/[a;b]:p-4",
        "peer-[.x]/bad$mod:p-4",
        "peer-[.x]/[a;b]:p-4",
        "not-[.x]/:p-4",
        "has-[.x]/:p-4",
        "in-[.x]/:p-4",
        "not-group-[.x]/bad$mod:p-4",
        "not-group-[.x]/bad):p-4",
        "not-group-[.x]/:p-4",
        "group-not-[.x]/bad$mod:p-4",
    ] {
        let mut ds = DesignSystem::new();
        let order: Vec<Option<usize>> = ds
            .get_class_order(&[caches_x, "[&:is(.x)]:p-4", "[.x]:p-4"])
            .into_iter()
            .map(|(_, o)| o)
            .collect();
        assert_eq!(
            order,
            vec![None, Some(1), Some(0)],
            "`{caches_x}` must cache inner `[.x]` before rejecting outer modifier"
        );
    }
    for skips_x in [
        "not-[.x]/foo:p-4",
        "not-[.x]/bad$mod:p-4",
        "has-[.x]/bad$mod:p-4",
        "in-[.x]/bad$mod:p-4",
        "group-[.x]/a/b:p-4",
        "group-[.x]/bad[:p-4",
        "group-[.x]/bad(:p-4",
    ] {
        let mut ds = DesignSystem::new();
        let order: Vec<Option<usize>> = ds
            .get_class_order(&[skips_x, "[&:is(.x)]:p-4", "[.x]:p-4"])
            .into_iter()
            .map(|(_, o)| o)
            .collect();
        assert_eq!(
            order,
            vec![None, Some(0), Some(1)],
            "`{skips_x}` must not cache inner `[.x]`"
        );
    }

    // 3. 失衡分隔符与带 modifier 的静态变体（含 `in-range/foo`）在解析期拒绝。
    let mut ds = DesignSystem::new();
    for bad_variant in [
        "hover)",
        "hover/foo",
        "in-range/foo",
        "in-range/",
        "data-open]]",
        "data-[10px]]",
        "min-[400px]foo",
        "[@media(a]",
        "group-hover/[a]b",
    ] {
        assert!(
            ds.parse_variant(bad_variant).is_none(),
            "`{bad_variant}` must fail variant parsing"
        );
    }

    // 4. `not` 拒绝顶层逗号 `supports-[…]` 与 `@*/[a,b]`，接受未触发解包的逗号形式。
    for rejected in [
        "not-supports-[(a:1),_(b:2)]:p-4",
        "not-supports-[not_(a:1),_(b:2)]:p-4",
        "not-supports-[selector(.a),_selector(.b)]:p-4",
        "not-supports-[_(a:1),_(b:2)]:p-4",
        "not-not-supports-[(a:1),_(b:2)]:p-4",
        "not-@md/[a,b]:p-4",
        "not-@min-[400px]/[a,b]:p-4",
        "not-@max-[400px]/[a,b]:p-4",
        "not-@[400px]/[a,b]:p-4",
    ] {
        assert!(
            ds.parse_candidate(rejected).is_some(),
            "`{rejected}` parses"
        );
        assert!(
            ds.compile_candidate(rejected).is_none(),
            "`{rejected}` must fail compilation"
        );
    }
    for accepted in [
        "not-supports-[display:flex,color:red]:p-4",
        "not-supports-[foo,bar]:p-4",
        "not-supports-[selector(.a,_.b)]:p-4",
        "not-supports-[((a:1),_(b:2))]:p-4",
        "not-supports-[_not_(a:1),_(b:2)]:p-4",
        "not-min-[1px,2px]:p-4",
        "not-@[1px,2px]:p-4",
        "@md/[a,b]:p-4",
    ] {
        assert!(
            ds.compile_candidate(accepted).is_some(),
            "`{accepted}` must compile under FullCascade parity"
        );
    }
    let mut themed_ds = DesignSystem::with_theme_overrides(&[("--my-comma-sup", "(a:1), (b:2)")]);
    assert!(
        themed_ds
            .compile_candidate("not-supports-[--theme(--my-comma-sup)]:p-4")
            .is_some()
    );
    assert!(
        themed_ds
            .compile_checked(
                "not-supports-[--theme(--my-comma-sup)]:p-4",
                CapabilityMatrix::CURRENT
            )
            .is_err()
    );

    // 5. `Qe()` 拆分：裸 `not-[@media]`/`not-[@supports]`/`not-[@container]` 与 `\n(` 编译通过，
    // 但 `CapabilityMatrix::CURRENT` 仍闭默认拒绝；`@mediax`/`@media\nscreen` 编译拒绝。
    for bare_qe in [
        "not-[@media]:p-4",
        "not-[@supports]:p-4",
        "not-[@container]:p-4",
        "not-[@media_]:p-4",
        "not-not-[@media]:p-4",
        "not-[@media\n(a)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(bare_qe).is_some(),
            "`{bare_qe}` must compile under Tailwind Qe() rules"
        );
        assert!(
            ds.compile_checked(bare_qe, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{bare_qe}` must still be rejected by CapabilityMatrix::CURRENT"
        );
    }
    for bad_qe in [
        "not-[@mediax]:p-4",
        "not-[@mediax(a)]:p-4",
        "not-[@media\nscreen]:p-4",
        "not-[@supportsx(a)]:p-4",
        "not-[@containerx(a)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(bad_qe).is_none(),
            "`{bad_qe}` must be rejected"
        );
    }

    // 6. 匹配括号栈 `/` 切分与 `natural_compare` 等长数字串线性跳步。
    assert!(ds.compile_candidate("[color:red]/50/60").is_none());
    assert!(ds.compile_candidate("[--x:a(b]/c)").is_none());
    assert!(ds.compile_candidate("w-[a(b]/c)").is_none());
    assert!(ds.compile_candidate("[color:rgb(1/2)]/50").is_some());
    let big_b = format!("a{}b", "9".repeat(500));
    let big_c = format!("a{}c", "9".repeat(500));
    assert_eq!(crate::order::natural_compare(&big_b, &big_c), -1);
    assert_eq!(crate::order::natural_compare(&big_b, &big_b), 0);
}
