//! 原始 CSS 语料同步、变体注入防护、`@property` 门禁与自定义主题前端测试。

use std::collections::HashMap;

use zenui_css::parser::{ParsedRule, parse_inline_style, parse_stylesheet};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::{CapabilityMatrix, Decl, PropertyId};

use crate::digest::sha256_hex;
use crate::order::{AstNode, Variant, VariantModifier, VariantValue, VariantValueKind};
use crate::utility::DesignSystem;
use crate::utility_capability::{VariantCtx, VariantThresholdLookup, check_variant_capability_ctx};

#[test]
fn raw_css_corpus_manifest_and_unified_parser_stay_in_sync() {
    let raw_json = include_str!("../corpus/raw-css.json");
    let raw_spec = include_str!("../corpus/raw-css-spec.mjs");
    let raw_gen = include_str!("../corpus/generate-raw-css.mjs");
    let raw_manifest = include_str!("../corpus/raw-css-manifest.json");

    let manifest: serde_json::Value =
        serde_json::from_str(raw_manifest).expect("valid raw-css-manifest.json");
    let corpus: serde_json::Value = serde_json::from_str(raw_json).expect("valid raw-css.json");

    assert_eq!(manifest["schema"].as_u64(), Some(1));
    assert_eq!(corpus["schema"].as_u64(), Some(1));
    assert_eq!(
        manifest["browser"].as_str(),
        Some("Chrome/158.0.8127.108"),
        "raw-css-manifest.json must pin the expected Chrome version"
    );
    assert_eq!(
        manifest["node"].as_str(),
        Some("v26.12.1"),
        "raw-css-manifest.json must pin the expected Node version"
    );
    assert!(
        manifest["command"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "raw-css-manifest.json must record the regeneration command"
    );
    assert_eq!(
        manifest["files"]["raw-css.json"]["sha256"].as_str(),
        Some(sha256_hex(raw_json.as_bytes()).as_str()),
        "raw-css.json sha256 mismatch against raw-css-manifest.json"
    );
    assert_eq!(
        manifest["files"]["raw-css-spec.mjs"]["sha256"].as_str(),
        Some(sha256_hex(raw_spec.as_bytes()).as_str()),
        "raw-css-spec.mjs sha256 mismatch against raw-css-manifest.json"
    );
    assert_eq!(
        manifest["files"]["generate-raw-css.mjs"]["sha256"].as_str(),
        Some(sha256_hex(raw_gen.as_bytes()).as_str()),
        "generate-raw-css.mjs sha256 mismatch against raw-css-manifest.json"
    );

    let entries = corpus["entries"].as_array().expect("entries array");
    assert_eq!(
        entries.len(),
        manifest["entry_count"].as_u64().unwrap() as usize
    );
    assert_eq!(entries.len(), 29);

    let mut by_id = HashMap::new();
    for entry in entries {
        let id = entry["id"].as_str().unwrap();
        assert!(
            by_id.insert(id, entry).is_none(),
            "duplicate raw-css id `{id}`"
        );
        let restricted = entry["restricted_css"].as_bool().unwrap();
        // `restricted_css: false` 条目（例如 `raw-where-zero-specificity`）用于验证 `FullCascade`
        // 档位下的完整选择器/特异性语义，有意不纳入 `css!` 受限选择器子集。
        let (profile, matrix) = if restricted {
            (SelectorProfile::Restricted, CapabilityMatrix::CURRENT)
        } else {
            (SelectorProfile::FullCascade, CapabilityMatrix::FULL_CASCADE)
        };

        // 1. 解析并校验所有 CSS 块（properties / base / components / utilities）。
        for field in ["properties_css", "base_css", "utilities_css"] {
            let css = entry[field].as_str().unwrap_or("");
            if !css.trim().is_empty() {
                let sheet = parse_stylesheet(css, profile)
                    .unwrap_or_else(|err| panic!("{id}.{field} failed to parse: {err}"));
                matrix
                    .check_stylesheet_css(css)
                    .unwrap_or_else(|err| panic!("{id}.{field} rejected: {err}"));
                for rule in &sheet.rules {
                    if let ParsedRule::Style { declarations, .. } = rule {
                        for decl in declarations {
                            let escaped = zenui_css::at_rule::escape_css_ident(&decl.property);
                            let text = if decl.important {
                                format!("{escaped}: {} !important", decl.raw_value)
                            } else if decl.property.starts_with("--") {
                                format!("{escaped}:{}", decl.raw_value)
                            } else {
                                format!("{escaped}: {}", decl.raw_value)
                            };
                            Decl::parse_inline(&text).unwrap_or_else(|err| {
                                panic!("{id}.{field} Decl intern failed: {err}")
                            });
                        }
                    }
                }
            }
        }
        for (idx, scope) in entry["components_css"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let css = scope.as_str().unwrap();
            let sheet = parse_stylesheet(css, profile)
                .unwrap_or_else(|err| panic!("{id}.components_css[{idx}] failed to parse: {err}"));
            matrix
                .check_stylesheet_css(css)
                .unwrap_or_else(|err| panic!("{id}.components_css[{idx}] rejected: {err}"));
            for rule in &sheet.rules {
                if let ParsedRule::Style { declarations, .. } = rule {
                    for decl in declarations {
                        let escaped = zenui_css::at_rule::escape_css_ident(&decl.property);
                        let text = if decl.important {
                            format!("{escaped}: {} !important", decl.raw_value)
                        } else if decl.property.starts_with("--") {
                            format!("{escaped}:{}", decl.raw_value)
                        } else {
                            format!("{escaped}: {}", decl.raw_value)
                        };
                        Decl::parse_inline(&text).unwrap_or_else(|err| {
                            panic!("{id}.components_css[{idx}] Decl intern failed: {err}")
                        });
                    }
                }
            }
        }

        // 2. 解析并校验 inline `style="…"` 声明文本。
        let inline = entry["inline_style"].as_str().unwrap_or("");
        if !inline.trim().is_empty() {
            let decls = parse_inline_style(inline)
                .unwrap_or_else(|err| panic!("{id}.inline_style failed to parse: {err}"));
            assert!(!decls.is_empty(), "{id}.inline_style parsed 0 declarations");
            matrix
                .check_inline_style_css(inline)
                .unwrap_or_else(|err| panic!("{id}.inline_style rejected: {err}"));
            Decl::parse_inline(inline)
                .unwrap_or_else(|err| panic!("{id}.inline_style Decl intern failed: {err}"));
        }
        let computed_map = entry["computed"].as_object().expect("computed object");
        assert!(!computed_map.is_empty(), "{id}: computed map is empty");
        for (prop, val) in computed_map {
            assert!(
                val.as_str().is_some_and(|s| !s.trim().is_empty()),
                "{id}.computed.{prop} must be non-empty"
            );
        }
    }

    // 3. 钉住关键语义反例的 Chrome 实测值（供 PR 2 resolve 级联对齐）。
    let computed = |id: &str, prop: &str| {
        by_id[id]["computed"][prop]
            .as_str()
            .unwrap_or_else(|| panic!("missing {id}.computed.{prop}"))
    };
    assert_eq!(
        computed("raw-inline-beats-utilities-normal", "padding-top"),
        "10px"
    );
    assert_eq!(
        computed("raw-utilities-important-beats-inline-normal", "padding-top"),
        "16px"
    );
    assert_eq!(
        computed(
            "raw-components-important-beats-utilities-important",
            "padding-top"
        ),
        "24px"
    );
    assert_eq!(
        computed(
            "raw-base-important-beats-components-important",
            "padding-top"
        ),
        "8px"
    );
    assert_eq!(
        computed("raw-inline-important-beats-all-layers", "padding-top"),
        "12px"
    );
    assert_eq!(
        computed(
            "raw-utilities-beats-high-specificity-components",
            "padding-top"
        ),
        "12px"
    );
    assert_eq!(
        computed("raw-parent-vs-child-scope-tiebreak", "padding-top"),
        "20px"
    );
    assert_eq!(
        by_id["raw-parent-vs-child-scope-tiebreak"]["scope_roles"],
        serde_json::json!(["child", "parent"])
    );
    assert_eq!(computed("raw-logical-padding-rtl", "padding-right"), "20px");
    assert_eq!(computed("raw-logical-padding-rtl", "padding-left"), "4px");
    assert_eq!(computed("raw-where-zero-specificity", "padding-top"), "6px");
    assert_eq!(computed("raw-media-range-match", "padding-top"), "24px");
    assert_eq!(computed("raw-media-range-miss", "padding-top"), "8px");
    assert_eq!(
        computed("raw-container-named-width-query", "padding-top"),
        "20px"
    );
    assert_eq!(
        computed("raw-supports-compound-condition", "padding-top"),
        "18px"
    );
    assert_eq!(
        computed("raw-var-iacvt-reverts-to-inherited", "color"),
        "rgb(10, 20, 30)"
    );
    assert_eq!(
        computed("raw-property-non-inherited-initial", "padding-top"),
        "10px"
    );

    // 所有 ADR-0075 采纳的 preflight 声明都必须能经统一解析器与 `PropertyId`/`Decl` 无损转换。
    for row in crate::tables::preflight::adopted() {
        let decl_text = format!("{}: {};", row.property, row.value);
        let parsed = parse_inline_style(&decl_text)
            .unwrap_or_else(|e| panic!("adopted preflight `{decl_text}` failed to parse: {e}"));
        assert_eq!(parsed.len(), 1);
        let prop_id = PropertyId::try_from_css_name(&parsed[0].property)
            .unwrap_or_else(|e| panic!("adopted preflight `{decl_text}` unknown property: {e}"));
        assert!(matches!(prop_id, PropertyId::Standard(_)));
        let interned = Decl::parse_inline(&decl_text)
            .unwrap_or_else(|e| panic!("adopted preflight `{decl_text}` failed to intern: {e}"));
        assert_eq!(interned.len(), 1);
    }
}

#[test]
fn candidate_semicolon_injection_rejected_across_named_variants_and_modifiers() {
    let mut ds = DesignSystem::new();
    for bad in [
        "@container/foo;bar",
        "data-foo;bar:p-4",
        "aria-foo;bar:p-4",
        "supports-foo;bar:p-4",
        "group-hover/foo;bar:p-4",
        "text-sm/foo;bar",
        "p-4;foo",
        "p-[10px;color:red]",
        "p-(--x;color:red)",
    ] {
        assert!(
            crate::candidate::parse_candidate(ds.variants(), bad).is_none(),
            "standalone parse_candidate must reject semicolon: `{bad}`"
        );
        assert!(
            ds.parse_candidate(bad).is_none(),
            "semicolon in candidate must be rejected at parse time: `{bad}`"
        );
        assert!(
            ds.compile_candidate(bad).is_none(),
            "semicolon in candidate must produce no rules: `{bad}`"
        );
    }
    assert!(
        crate::candidate::parse_candidate(ds.variants(), "content-['a;b']").is_some(),
        "quoted semicolon inside arbitrary value remains valid"
    );
}

#[test]
fn at_property_capability_gate_checks_at_root_and_rejects_splice_breakouts() {
    let mut ds = DesignSystem::new();
    ds.register_static_utility(
        "at-root-bad-prop",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@property",
            "--bad",
            vec![AstNode::decl("syntax", "\"<bogus>\"")],
        )])],
    );
    ds.register_static_utility(
        "at-root-good-prop",
        vec![AstNode::at_root(vec![AstNode::at_rule(
            "@property",
            "--good",
            vec![
                AstNode::decl("syntax", "\"<length>\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "0px"),
            ],
        )])],
    );
    ds.register_static_utility(
        "prop-important-desc",
        vec![AstNode::at_rule(
            "@property",
            "--imp",
            vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::Declaration {
                    property: "inherits".to_owned(),
                    value: Some("false".to_owned()),
                    important: true,
                },
            ],
        )],
    );
    ds.register_static_utility(
        "prop-params-breakout",
        vec![AstNode::at_rule(
            "@property",
            "--x { syntax: \"*\"; inherits: false; } @supports (display: bogus)",
            vec![AstNode::decl("syntax", "\"*\"")],
        )],
    );
    ds.register_static_utility(
        "prop-val-breakout",
        vec![AstNode::at_rule(
            "@property",
            "--val-esc",
            vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false; } @supports (display: bogus) { --y: 1"),
            ],
        )],
    );
    ds.register_static_utility(
        "prop-unclosed-comment",
        vec![AstNode::at_rule(
            "@property",
            "--x/*",
            vec![AstNode::decl(
                "syntax",
                "*/ { syntax: \"*\"; inherits: false; }",
            )],
        )],
    );
    ds.register_static_utility(
        "prop-trailing-backslash",
        vec![AstNode::at_rule(
            "@property",
            "--bs",
            vec![
                AstNode::decl("syntax", "\"<length>\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "0px\\"),
            ],
        )],
    );

    ds.register_static_utility(
        "prop-hex-escaped-name",
        vec![AstNode::at_rule(
            "@property",
            "--\\61",
            vec![
                AstNode::decl("syntax", "\"<length>\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "0px"),
            ],
        )],
    );
    ds.register_static_utility(
        "prop-params-trailing-backslash",
        vec![AstNode::at_rule(
            "@property",
            "--x\\",
            vec![
                AstNode::decl("syntax", "\"*\""),
                AstNode::decl("inherits", "false"),
            ],
        )],
    );

    for bad in [
        "at-root-bad-prop",
        "prop-important-desc",
        "prop-params-breakout",
        "prop-val-breakout",
        "prop-unclosed-comment",
        "prop-trailing-backslash",
        "prop-params-trailing-backslash",
    ] {
        assert!(
            ds.compile_checked(bad, CapabilityMatrix::CURRENT).is_err(),
            "malformed or breakout @property utility must fail CURRENT: `{bad}`"
        );
    }
    assert!(
        ds.compile_checked("at-root-good-prop", CapabilityMatrix::CURRENT)
            .is_ok(),
        "valid @property inside AtRoot must pass CURRENT"
    );
    assert!(
        ds.compile_checked("prop-hex-escaped-name", CapabilityMatrix::CURRENT)
            .is_ok(),
        "valid hex-escaped @property name `--\\61` must pass CURRENT"
    );
}

#[test]
fn theme_default_border_width_and_color_namespaces_match_tailwind_v4() {
    let mut ds = DesignSystem::with_theme_overrides(&[
        ("--default-border-width", "3px"),
        ("--box-shadow-color-x", "#123456"),
        ("--color-x", "#abcdef"),
        ("--background-color-y", "#654321"),
        ("--color-y", "#fedcba"),
    ]);

    let decl_value = |ds: &mut DesignSystem, cand: &str, prop: &str| -> String {
        let compiled = ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("candidate `{cand}` should compile"));
        fn find_decl(nodes: &[AstNode], prop: &str) -> Option<String> {
            for node in nodes {
                match node {
                    AstNode::Declaration {
                        property,
                        value: Some(v),
                        ..
                    } if property == prop => return Some(v.clone()),
                    AstNode::Rule { nodes, .. }
                    | AstNode::AtRule { nodes, .. }
                    | AstNode::AtRoot { nodes } => {
                        if let Some(found) = find_decl(nodes, prop) {
                            return Some(found);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        compiled
            .emissions()
            .iter()
            .find_map(|em| find_decl(&em.nodes, prop))
            .unwrap_or_else(|| {
                panic!(
                    "candidate `{cand}` missing `{prop}`: {:?}",
                    compiled.emissions()
                )
            })
    };

    for (cand, width_prop) in [
        ("border", "border-width"),
        ("border-t", "border-top-width"),
        ("border-r", "border-right-width"),
        ("border-b", "border-bottom-width"),
        ("border-l", "border-left-width"),
        ("border-x", "border-inline-width"),
        ("border-y", "border-block-width"),
        ("border-s", "border-inline-start-width"),
        ("border-e", "border-inline-end-width"),
    ] {
        assert_eq!(decl_value(&mut ds, cand, width_prop), "3px");
    }
    assert_eq!(
        decl_value(&mut ds, "divide-x", "border-inline-start-width"),
        "calc(3px * var(--tw-divide-x-reverse))"
    );
    assert_eq!(
        decl_value(&mut ds, "divide-x", "border-inline-end-width"),
        "calc(3px * calc(1 - var(--tw-divide-x-reverse)))"
    );
    assert_eq!(
        decl_value(&mut ds, "divide-y", "border-top-width"),
        "calc(3px * var(--tw-divide-y-reverse))"
    );
    assert_eq!(
        decl_value(&mut ds, "divide-y", "border-bottom-width"),
        "calc(3px * calc(1 - var(--tw-divide-y-reverse)))"
    );

    assert!(
        decl_value(&mut ds, "inset-shadow-x", "--tw-inset-shadow-color")
            .contains("var(--box-shadow-color-x)")
    );
    assert_eq!(
        decl_value(&mut ds, "from-y", "--tw-gradient-from"),
        "var(--background-color-y)"
    );
    assert_eq!(
        decl_value(&mut ds, "via-y", "--tw-gradient-via"),
        "var(--background-color-y)"
    );
    assert_eq!(
        decl_value(&mut ds, "to-y", "--tw-gradient-to"),
        "var(--background-color-y)"
    );
}

#[test]
fn custom_theme_named_breakpoint_and_container_variants_enforce_static_lengths() {
    let mut bad_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-sm", "bogus"),
        ("--breakpoint-xl", "var(--bp)"),
        ("--breakpoint-tablet", "var(--bp)"),
        ("--breakpoint-bad", "bogus"),
        ("--container-md", "bogus"),
        ("--container-box", "10cqw"),
        ("--container-varc", "var(--cq)"),
    ]);
    for cand in [
        "sm:p-4",
        "min-sm:p-4",
        "max-sm:p-4",
        "tablet:p-4",
        "not-tablet:p-4",
        "bad:p-4",
        "@md:p-4",
        "@box:p-4",
        "@min-box:p-4",
        "@max-box:p-4",
        "not-@box:p-4",
    ] {
        assert!(
            bad_ds
                .compile_checked(cand, CapabilityMatrix::CURRENT)
                .is_err(),
            "custom theme variant with non-static/unsupported threshold must fail compile_checked: `{cand}`"
        );
        let compiled = bad_ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("candidate `{cand}` should still compile structurally"));
        assert!(
            compiled
                .check_capability(CapabilityMatrix::CURRENT)
                .is_err(),
            "standalone CompiledCandidate::check_capability must match compile_checked and reject `{cand}`"
        );
    }
    // Tailwind 4.3.5 非对称行为：静态断点允许 `var()` 编译（`FULL_CASCADE` 通过、`CURRENT` 拒），
    // 而功能断点与 `@*` 容器断点遇 `var()` 直接返回 `None`。
    for var_static in ["tablet:p-4", "xl:p-4"] {
        assert!(
            bad_ds
                .compile_checked(var_static, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "static breakpoint resolving to var() must compile in FULL_CASCADE: `{var_static}`"
        );
        assert!(
            bad_ds
                .compile_checked(var_static, CapabilityMatrix::CURRENT)
                .is_err(),
            "static breakpoint resolving to var() must fail CURRENT: `{var_static}`"
        );
    }
    for var_func in [
        "min-tablet:p-4",
        "max-tablet:p-4",
        "min-xl:p-4",
        "max-xl:p-4",
        "@varc:p-4",
        "@min-varc:p-4",
        "@max-varc:p-4",
    ] {
        assert!(
            bad_ds.compile_candidate(var_func).is_none(),
            "functional breakpoint/container resolving to var() must return None: `{var_func}`"
        );
        assert_eq!(
            bad_ds.compile_checked(var_func, CapabilityMatrix::CURRENT),
            Ok(None)
        );
    }

    let mut good_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-tablet", "48rem"),
        ("--container-box", "30rem"),
    ]);
    for cand in [
        "tablet:p-4",
        "min-tablet:p-4",
        "max-tablet:p-4",
        "not-tablet:p-4",
        "@box:p-4",
        "@min-box:p-4",
        "@max-box:p-4",
    ] {
        assert!(
            good_ds
                .compile_checked(cand, CapabilityMatrix::CURRENT)
                .expect("valid custom theme variant must pass CURRENT")
                .is_some(),
            "valid custom theme variant must compile: `{cand}`"
        );
        let compiled = good_ds
            .compile_candidate(cand)
            .unwrap_or_else(|| panic!("valid candidate `{cand}` must compile"));
        assert!(
            compiled.check_capability(CapabilityMatrix::CURRENT).is_ok(),
            "standalone CompiledCandidate::check_capability must accept valid custom threshold `{cand}`"
        );
    }

    for bad_mix in [
        "text-[color-mix(in_srgb_shorter_var(--x),red,blue)]",
        "text-[color-mix(in_oklab,red_blue_var(--x))]",
    ] {
        assert!(
            good_ds
                .compile_checked(bad_mix, CapabilityMatrix::CURRENT)
                .is_err(),
            "unsatisfiable var() color-mix() must fail CURRENT: `{bad_mix}`"
        );
    }
    assert!(
        good_ds
            .compile_checked(
                "text-[color-mix(in_oklch_var(--m)_hue,red,blue)]",
                CapabilityMatrix::CURRENT,
            )
            .expect("valid dynamic color-mix() must pass CURRENT")
            .is_some()
    );
}

#[test]
fn tailwind_v4_modifier_forwarding_named_charset_nth_and_property_parity() {
    let mut ds = DesignSystem::new();

    // 1. `not-`/`has-`/`in-` 透传 `/modifier` 到内层变体（与 Tailwind 4.3.5 一致）。
    for current_ok in [
        "in-group-hover/sidebar:p-4",
        "in-peer-checked/name:p-4",
        "not-@md/card:p-4",
    ] {
        assert!(
            ds.compile_checked(current_ok, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("expected CURRENT ok for `{current_ok}`: {e:?}"))
                .is_some(),
            "forwarded modifier candidate must compile under CURRENT: `{current_ok}`"
        );
    }
    for full_only in [
        "not-group-hover/name:p-4",
        "has-peer-checked/sidebar:p-4",
        "not-in-group-hover/sidebar:p-4",
        "not-group-hover/[foo]:p-4",
    ] {
        assert!(
            ds.compile_checked(full_only, CapabilityMatrix::FULL_CASCADE)
                .expect("FULL_CASCADE must accept forwarded modifier candidate")
                .is_some(),
            "forwarded modifier candidate must compile under FULL_CASCADE: `{full_only}`"
        );
        assert!(
            ds.compile_checked(full_only, CapabilityMatrix::CURRENT)
                .is_err(),
            "`group`/`peer`/`in` inside `not`/`has` must return Unsupported under CURRENT, not Ok(None): `{full_only}`"
        );
    }
    // 静态内层变体仍拒绝 `/modifier`。
    for bad_forward in [
        "has-checked/foo:p-4",
        "not-hover/foo:p-4",
        "in-focus/foo:p-4",
        "group-hover/foo/bar:p-4",
        "not-group-hover/foo/bar:p-4",
    ] {
        assert!(
            ds.compile_candidate(bad_forward).is_none(),
            "modifier on static inner variant or double slash must be rejected: `{bad_forward}`"
        );
    }

    // 2. 命名变体值、修饰符字符集、`nth-*` 规范非负整数与任意属性首字符对齐 Tailwind 4.3.5；
    //    `(--var)` 简写同时按 CSS 单 token 自定义属性名闭默认校验。
    for rejected in [
        "nth-odd:p-4",
        "nth-even:p-4",
        "nth-2n+1:p-4",
        "nth--1:p-4",
        "nth-01:p-4",
        "nth-last-odd:p-4",
        "nth-of-type-even:p-4",
        "nth-last-of-type-2n+1:p-4",
        "aria-checked=true:p-4",
        "aria-a.b:p-4",
        "data-a.b:p-4",
        "group-hover/a=b:p-4",
        "not-group-hover/a=b:p-4",
        "@md/a=b:p-4",
        "bg-red-500/a=b",
        "[Color:red]",
        "p-(--x:1)",
        "p-(--a.b)",
    ] {
        assert!(
            ds.compile_candidate(rejected).is_none(),
            "rejected candidate spelling must return None: `{rejected}`"
        );
        let order = ds.get_class_order(&[rejected]);
        assert_eq!(
            order[0].1, None,
            "rejected candidate must get None rank: `{rejected}`"
        );
    }

    for accepted in [
        "nth-0:p-4",
        "nth-2:p-4",
        "nth-last-0:p-4",
        "nth-of-type-3:p-4",
        "nth-last-of-type-1:p-4",
        "nth-[odd]:p-4",
        "nth-[2n+1]:p-4",
        "data-open:p-4",
        "data-a_b:p-4",
        "aria-checked:p-4",
        "group-hover/sidebar:p-4",
        "[color:red]",
        "[--Foo:1px]",
        "p-(--foo-bar)",
    ] {
        assert!(
            ds.compile_checked(accepted, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid candidate `{accepted}` failed CURRENT: {e:?}"))
                .is_some(),
            "valid candidate must pass CURRENT: `{accepted}`"
        );
    }
}

#[test]
fn data_and_aria_auto_quoted_variants_pass_current_capability_matrix() {
    let mut ds = DesignSystem::new();

    for accepted in [
        "data-[step=1]:p-4",
        "data-[state=hello_world]:p-4",
        "data-[foo=bar.baz]:p-4",
        "data-[foo=bar/baz]:p-4",
        "data-[foo=123_i]:p-4",
        "data-[foo=123_I]:p-4",
        "data-[foo=123_s]:p-4",
        "data-[foo=123_S]:p-4",
        "data-[foo=bar_x]:p-4",
        "data-[foo=bar=baz]:p-4",
        "data-[foo=]:p-4",
        "data-[foo~=bar_baz]:p-4",
        "data-[foo^=123]:p-4",
        "data-[foo$=bar.baz]:p-4",
        "data-[foo*=a/b]:p-4",
        "aria-[valuenow=50]:p-4",
        "aria-[label=Close_dialog]:p-4",
        "aria-checked:p-4",
        "aria-[checked]:p-4",
        "group-data-[step=1]:p-4",
        "not-data-[step=1]:p-4",
        "peer-aria-[valuenow=50]:p-4",
        "has-data-[step=1]:p-4",
        "in-data-[state=hello_world]:p-4",
        "data-[foo=a'b']:p-4",
        r#"data-[foo=bar\"baz]:p-4"#,
    ] {
        assert!(
            ds.compile_checked(accepted, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!(
                    "valid data/aria variant `{accepted}` failed CURRENT: {e:?}"
                ))
                .is_some(),
            "valid data/aria variant must pass CURRENT: `{accepted}`"
        );
    }

    for rejected_in_current in [
        "data-[foo|=en]:p-4",
        r#"data-[foo="a""b"]:p-4"#,
        r#"data-[foo="a"_"b"]:p-4"#,
        r#"data-[foo=a"b"]:p-4"#,
        "data-[foo=bar\nbaz]:p-4",
    ] {
        assert!(
            ds.compile_checked(rejected_in_current, CapabilityMatrix::CURRENT)
                .is_err(),
            "invalid/unsupported data/aria selector must fail closed in CURRENT: `{rejected_in_current}`"
        );
    }

    // 程序直接构造携带非法 `/modifier` 的非 `@*` 功能变体也必须在能力门禁层闭默认拒绝。
    let bad_programmatic = Variant::Functional {
        root: "data".to_owned(),
        value: Some(VariantValue {
            value: "open".to_owned(),
            kind: VariantValueKind::Named,
        }),
        modifier: Some(VariantModifier {
            value: "foo".to_owned(),
            arbitrary: false,
        }),
    };
    assert!(
        check_variant_capability_ctx(
            &bad_programmatic,
            CapabilityMatrix::CURRENT,
            VariantCtx::default(),
            VariantThresholdLookup::Registry(ds.variants()),
        )
        .is_err(),
        "programmatic non-container functional variant with /modifier must fail closed"
    );
}

#[test]
fn inner_whitespace_in_arbitrary_properties_values_shorthands_and_modifiers() {
    let mut ds = DesignSystem::new();

    for (cls, expected_prop, expected_val) in [
        ("[color: red]", "color", " red"),
        ("[color:red ]", "color", "red "),
        ("[color:\tred]", "color", "\tred"),
        ("[--foo: 1px]", "--foo", " 1px"),
        ("[--foo: ]", "--foo", " "),
        (
            "[color:red]/[ 50% ]",
            "color",
            "color-mix(in oklab, red  50% , transparent)",
        ),
        ("w-[10px ]", "width", "10px "),
        ("w-[ 10px]", "width", " 10px"),
        ("w-[var(--x, 1px)]", "width", "var(--x, 1px)"),
        ("w-[calc(10px + 2px)]", "width", "calc(10px + 2px)"),
        ("p-[10px 20px]", "padding", "10px 20px"),
        (
            "bg-[rgb(1 2 3 / 0.5)]",
            "background-color",
            "rgb(1 2 3 / 0.5)",
        ),
        ("w-[length: 10px]", "width", " 10px"),
        ("p-(--x, 1rem)", "padding", "var(--x, 1rem)"),
        ("p-(--x )", "padding", "var(--x )"),
        ("p-(--x , 1rem)", "padding", "var(--x , 1rem)"),
        ("p-(--x\t)", "padding", "var(--x\t)"),
        ("p-(length:--x, 1rem)", "padding", "var(--x, 1rem)"),
        (
            "bg-red-500/[0.5 ]",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) 50%, transparent)",
        ),
        (
            "bg-red-500/[ 0.5]",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) 50%, transparent)",
        ),
        (
            "bg-red-500/(--op, 0.5)",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) var(--op, 0.5), transparent)",
        ),
        (
            "bg-red-500/(--op )",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) var(--op ), transparent)",
        ),
    ] {
        let compiled = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| {
                panic!("valid inner-whitespace candidate `{cls}` failed CURRENT: {e:?}")
            })
            .unwrap_or_else(|| panic!("valid inner-whitespace candidate `{cls}` returned None"));
        let has_decl = compiled.all_nodes().any(|node| {
            matches!(
                node,
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == expected_prop && v == expected_val
            )
        });
        assert!(
            has_decl,
            "candidate `{cls}` expected `{expected_prop}: {expected_val:?}`, got {:?}",
            compiled.emissions()
        );
    }

    for compile_only in [
        "[color :red]",
        "[color: ]",
        "w-[ length:10px]",
        "text-[ 10px]",
    ] {
        assert!(
            ds.compile_candidate(compile_only).is_some(),
            "Tailwind-compilable candidate `{compile_only}` must parse/compile"
        );
        assert!(
            ds.compile_checked(compile_only, CapabilityMatrix::CURRENT)
                .is_err(),
            "invalid CSS declaration from `{compile_only}` must fail closed in CURRENT"
        );
    }

    for rejected in [
        " p-4",
        "p-4 ",
        "p-4 m-4",
        "[ color:red]",
        "[\tcolor:red]",
        "[ --foo:1px]",
        "[color:red]/ 50",
        "[color:red]/50 ",
        "[color:red] /50",
        "[color:red] !",
        "! [color:red]",
        "w-[10px] ",
        " w-[10px]",
        "w -[10px]",
        "w- [10px]",
        "w-[ ]",
        "w-[\t]",
        "w-[length: ]",
        "p-( --x)",
        "p-(length: --x)",
        "p-(--foo bar)",
        "bg-red-500/(--foo bar)",
        "bg-red-500/ 50",
        "bg-red-500/50 ",
        "- p-4",
        "p-4 !",
        "! p-4",
    ] {
        assert!(
            ds.compile_candidate(rejected).is_none(),
            "outer/invalid whitespace candidate `{rejected}` must return None"
        );
    }

    for probe in ["[.a]:[ color:red]", "[.a]:w-[10px] ", "[.a]:p-( --x)"] {
        let mut fresh = DesignSystem::new();
        let ranks: Vec<Option<usize>> = fresh
            .get_class_order(&[probe, "[&:is(.a)]:p-4", "[.a]:p-4"])
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        assert_eq!(
            ranks,
            vec![None, Some(1), Some(0)],
            "rejected utility after valid variant `{probe}` must preserve RTL variant caching"
        );
    }

    for (probe, expected) in [
        ("[.a]:[color: red]", vec![Some(1), Some(2), Some(0)]),
        ("[.a]:w-[10px ]", vec![Some(0), Some(2), Some(1)]),
        ("[.a]:p-(--x, 1rem)", vec![Some(0), Some(2), Some(1)]),
    ] {
        let mut fresh = DesignSystem::new();
        let ranks: Vec<Option<usize>> = fresh
            .get_class_order(&[probe, "[&:is(.a)]:p-4", "[.a]:p-4"])
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        assert_eq!(
            ranks, expected,
            "compilable inner-whitespace candidate `{probe}` must match Tailwind class order"
        );
    }
}

#[test]
fn post_split_arbitrary_property_balance_crlf_decoding_and_not_container_ast_parity() {
    let mut ds = DesignSystem::new();

    // 1. 任意属性 `[prop:val]` 按首个 `:` 拆分后两侧均须保持括号/引号/尾随反斜杠平衡。
    for rejected in [
        "[a(b:c):d]",
        "[a[b:c]:d]",
        "[--a(b:c):d]",
        "[--a[b:c]:d]",
        "[a\"b:c\":d]",
        "[a'b:c':d]",
        "[a{b:c}:d]",
        "[a\\:b:c]",
    ] {
        assert!(
            ds.compile_candidate(rejected).is_none(),
            "post-split unbalanced arbitrary property must return None: `{rejected}`"
        );
    }
    let mut fresh = DesignSystem::new();
    let ranks: Vec<Option<usize>> = fresh
        .get_class_order(&["[.a]:[a(b:c):d]", "[&:is(.a)]:p-4", "[.a]:p-4"])
        .into_iter()
        .map(|(_, r)| r)
        .collect();
    assert_eq!(
        ranks,
        vec![None, Some(1), Some(0)],
        "rejected post-split arbitrary property must preserve RTL variant caching"
    );
    for compile_only in ["[--a(b):c]", "[--a[b]:c]", "[a():b]"] {
        assert!(
            ds.compile_checked(compile_only, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "balanced arbitrary property `{compile_only}` must compile in FULL_CASCADE"
        );
        assert!(
            ds.compile_checked(compile_only, CapabilityMatrix::CURRENT)
                .is_err(),
            "invalid CSS property ident `{compile_only}` must fail closed in CURRENT"
        );
    }

    // 2. 不含 `(` 保留 `\r\n`、含 `(` 经 `FlatValueAst` 归约 `\r\n` → `\n`（对齐 Tailwind `ir()`）。
    for (cls, expected_prop, expected_val) in [
        ("w-[10px\r\n]", "width", "10px\r\n"),
        ("p-[10px\r\n20px]", "padding", "10px\r\n20px"),
        ("[color:red\r\n]", "color", "red\r\n"),
        (
            "bg-red-500/[50%\r\n]",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) 50%\r\n, transparent)",
        ),
        ("w-[calc(10px\r\n+1px)]", "width", "calc(10px\n + 1px)"),
        ("w-[var(--a)\r\n]", "width", "var(--a)\n"),
        (
            "bg-red-500/(--a,\r\n0.5)",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) var(--a,\n0.5), transparent)",
        ),
    ] {
        let compiled = ds
            .compile_candidate(cls)
            .unwrap_or_else(|| panic!("CRLF candidate `{cls}` must compile"));
        let has_decl = compiled.all_nodes().any(|node| {
            matches!(
                node,
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == expected_prop && v == expected_val
            )
        });
        assert!(
            has_decl,
            "CRLF candidate `{cls}` expected `{expected_prop}: {expected_val:?}`, got {:?}",
            compiled.emissions()
        );
    }
    // CSS 字符串字面量内的未转义换行触发 `<bad-string-token>`（可引发分号逃逸），解析期闭默认拒绝。
    for bad_string_newline in ["content-[\"a\r\nb\"]", "content-[\"a\n;color:red\"]"] {
        assert!(
            ds.compile_candidate(bad_string_newline).is_none(),
            "unescaped newline inside CSS string `{bad_string_newline:?}` must fail closed"
        );
    }
    let data_crlf = ds
        .compile_candidate("data-[foo=a\r\nb]:p-4")
        .expect("data-[foo=a\\r\\nb]:p-4 must compile");
    assert!(matches!(
        data_crlf.candidate().variants.as_slice(),
        [Variant::Functional {
            root,
            value: Some(VariantValue {
                value,
                kind: VariantValueKind::Arbitrary,
            }),
            ..
        }] if root == "data" && value == "foo=a\r\nb"
    ));
    for crlf_ok in [
        "w-[10px\r\n]",
        "p-[10px\r\n20px]",
        "[color:red\r\n]",
        "bg-red-500/[50%\r\n]",
        "data-[foo=a\r\n]:p-4",
    ] {
        assert!(
            ds.compile_checked(crlf_ok, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid CRLF `{crlf_ok:?}` failed CURRENT: {e:?}"))
                .is_some()
        );
    }
    assert!(
        ds.compile_checked("data-[foo=a\r\nb]:p-4", CapabilityMatrix::CURRENT)
            .is_err(),
        "raw newline inside quoted data-* attribute value must fail closed in CURRENT"
    );

    // 3. `not-[@media/@container ...]` 按 ECMA-262 `trim_js` 与 `FlatValueAst` 精确门禁。
    for ok_not in [
        "not-[@media_\u{00A0}not_(width>=1px)]:p-4",
        "not-[@media_\u{FEFF}not_(width>=1px)]:p-4",
        "not-[@container_\u{00A0}not_(width>=1px)]:p-4",
        "not-[@container_\u{FEFF}not_(width>=1px)]:p-4",
    ] {
        assert!(
            ds.compile_checked(ok_not, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("JS-trimmed `{ok_not:?}` failed CURRENT: {e:?}"))
                .is_some()
        );
    }
    for err_not in [
        "not-[@media_\u{0085}not_(width>=1px)]:p-4",
        "not-[@container_\u{0085}(width>=1px)]:p-4",
        "not-[@container_card\x0C(width>=1px)]:p-4",
    ] {
        assert!(
            ds.compile_checked(err_not, CapabilityMatrix::CURRENT)
                .is_err(),
            "non-JS-whitespace / form-feed container prelude `{err_not:?}` must fail closed in CURRENT"
        );
    }
}

#[test]
fn arbitrary_at_rule_qe_trim_not_supports_order_supports_ast_and_named_var_thresholds() {
    use zenui_style::cascade::CapabilityStatus;

    let mut ds = DesignSystem::new();

    // 1. 任意 at-rule 在 `not_depth == 0` 与关键字紧贴 ECMA-262 空白时与 Tailwind `Qe()` 保持一致。
    for active in [
        "[@media_\u{00A0}(width>=1px)]:p-4",
        "[@media_\u{FEFF}(width>=1px)]:p-4",
        "[@media_(width>=1px)\u{00A0}]:p-4",
        "[@container_\u{00A0}(width>=1px)]:p-4",
        "[@container_\u{FEFF}(width>=1px)]:p-4",
        "[@supports_\u{00A0}(display:flex)]:p-4",
        "[@supports_\u{FEFF}(display:flex)]:p-4",
        "[@supports_(display:flex)\u{00A0}]:p-4",
        "[@media\u{00A0}(width>=1px)]:p-4",
        "not-[@media\u{00A0}(width>=1px)]:p-4",
        "[@media\u{00A0}_(width>=1px)]:p-4",
        "not-[@media\u{00A0}_(width>=1px)]:p-4",
        "[@container\u{00A0}(width>=1px)]:p-4",
        "not-[@container\u{00A0}(width>=1px)]:p-4",
        "[@supports\u{00A0}(display:flex)]:p-4",
        "[@supports/*x*/(display:flex)]:p-4",
        r"[@sup\70_orts(display:flex)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(active, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("valid Qe() at-rule `{active:?}` failed CURRENT: {e:?}"))
            .unwrap_or_else(|| panic!("valid Qe() at-rule `{active:?}` returned None"));
        assert!(
            !compiled.is_empty(),
            "active at-rule `{active:?}` must retain emissions"
        );
    }
    for pruned in [
        "[@supports_\u{00A0}(display:table)]:p-4",
        "not-[@supports\u{00A0}(display:flex)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(pruned, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("prunable Qe() at-rule `{pruned:?}` failed CURRENT: {e:?}"))
            .unwrap_or_else(|| panic!("prunable Qe() at-rule `{pruned:?}` returned None"));
        assert!(
            compiled.is_empty(),
            "false `@supports` branch `{pruned:?}` must prune cleanly"
        );
    }
    for starting in [
        "[@starting-style_\u{00A0}]:p-4",
        "[@starting-style\u{00A0}]:p-4",
    ] {
        let err = ds
            .compile_checked(starting, CapabilityMatrix::CURRENT)
            .expect_err("`@starting-style` must remain deferred S06 in CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step: "S06", .. }),
            "`{starting:?}` expected Deferred(S06), got {err:?}"
        );
    }
    for rejected in [
        "[@media\u{0085}(width>=1px)]:p-4",
        "[@media_\u{0085}(width>=1px)]:p-4",
        "supports-[\u{00A0}(display:flex)]:p-4",
        "supports-[(display:flex)\u{00A0}]:p-4",
        "min-[\u{00A0}40rem]:p-4",
        "@[\u{00A0}30rem]:p-4",
        "nth-[\u{00A0}2n+1]:p-4",
    ] {
        assert!(
            ds.compile_checked(rejected, CapabilityMatrix::CURRENT)
                .is_err(),
            "untrimmed non-Qe() / non-JS whitespace `{rejected:?}` must fail closed in CURRENT"
        );
    }

    // 2. `not-supports-*` 在取反与 `trim_js` 之后再解析 `@supports` 条件语法。
    for active in [
        "not-supports-[not_(display:flex)_and_(color:red)]:p-4",
        "not-supports-[not(display:flex)_and_(color:red)]:p-4",
        "not-supports-[\u{00A0}(display:table)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(active, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("valid negated `{active:?}` failed CURRENT: {e:?}"))
            .unwrap_or_else(|| panic!("valid negated `{active:?}` returned None"));
        assert!(!compiled.is_empty(), "`{active:?}` must stay active");
    }
    for pruned in [
        "not-supports-[\u{00A0}(display:flex)]:p-4",
        "not-supports-[\u{FEFF}(display:flex)]:p-4",
        "not-supports-[(display:flex)\u{00A0}]:p-4",
    ] {
        let compiled = ds
            .compile_checked(pruned, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("prunable negated `{pruned:?}` failed CURRENT: {e:?}"))
            .unwrap_or_else(|| panic!("prunable negated `{pruned:?}` returned None"));
        assert!(compiled.is_empty(), "`{pruned:?}` must prune cleanly");
    }
    for bad_supports in [
        "not-not-supports-[not_(display:flex)_and_(color:red)]:p-4",
        "supports-[not_(display:flex)_and_(color:red)]:p-4",
        "supports-[(display:flex)\rand(color:red)]:p-4",
        "supports-[(display:flex)\ror(color:red)]:p-4",
        "supports-[(\rnot(display:flex))]:p-4",
        "supports-[((display:flex)_/*_selector(*/and(color:red)/*)*/)]:p-4",
    ] {
        assert!(
            ds.compile_checked(bad_supports, CapabilityMatrix::CURRENT)
                .is_err(),
            "invalid `@supports` query `{bad_supports:?}` must fail closed in CURRENT"
        );
    }
    let crlf_supports = ds
        .compile_checked(
            "supports-[(display:flex)\r\nand(color:red)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .expect("CRLF supports query must pass CURRENT")
        .expect("CRLF supports query must compile");
    assert!(!crlf_supports.is_empty());
    for semi_rejected in [
        "not-supports-[display:flex;color:red]:p-4",
        "not-supports-[not_(display:flex);color:red]:p-4",
    ] {
        assert!(ds.compile_candidate(semi_rejected).is_none());
    }

    // 3. 命名 `min-*`/`max-*`/`@*` 与 Tailwind 4.3.5 一致拒绝空值与 `var(`，同时支持 `.`→`_` 主题键回退。
    let overrides = [
        ("--breakpoint-foo", "var(--bar)"),
        ("--breakpoint-empty", ""),
        ("--container-foo", "var(--bar)"),
        ("--container-empty", ""),
        ("--breakpoint-1_5", "30rem"),
        ("--container-2_5xl", "45rem"),
    ];
    for mut themed in [
        DesignSystem::with_theme_overrides(&overrides),
        DesignSystem::with_theme_inline_overrides(&overrides),
    ] {
        for static_ok in ["foo:p-4", "empty:p-4", "not-foo:p-4"] {
            assert!(
                themed.compile_candidate(static_ok).is_some(),
                "static breakpoint `{static_ok}` must compile"
            );
            assert!(
                themed
                    .compile_checked(static_ok, CapabilityMatrix::CURRENT)
                    .is_err(),
                "non-static breakpoint length `{static_ok}` must fail closed in CURRENT"
            );
        }
        let order = themed.get_class_order(&[
            "foo:p-4",
            "min-foo:p-4",
            "max-foo:p-4",
            "@foo:p-4",
            "@min-foo:p-4",
            "@max-foo:p-4",
            "empty:p-4",
            "min-empty:p-4",
            "max-empty:p-4",
            "@empty:p-4",
            "not-min-foo:p-4",
            "not-@foo:p-4",
            "sm:p-4",
            "md:p-4",
        ]);
        let rank_of = |name: &str| order.iter().find(|(c, _)| *c == name).unwrap().1;
        assert!(rank_of("empty:p-4").unwrap() < rank_of("sm:p-4").unwrap());
        assert!(rank_of("sm:p-4").unwrap() < rank_of("md:p-4").unwrap());
        assert!(rank_of("md:p-4").unwrap() < rank_of("foo:p-4").unwrap());
        for none_cls in [
            "min-foo:p-4",
            "max-foo:p-4",
            "@foo:p-4",
            "@min-foo:p-4",
            "@max-foo:p-4",
            "min-empty:p-4",
            "max-empty:p-4",
            "@empty:p-4",
            "not-min-foo:p-4",
            "not-@foo:p-4",
            "1.5:p-4",
        ] {
            assert!(
                themed.compile_candidate(none_cls).is_none(),
                "`{none_cls}` must return None"
            );
            assert_eq!(
                themed.compile_checked(none_cls, CapabilityMatrix::CURRENT),
                Ok(None),
                "`{none_cls}` must return Ok(None) in compile_checked"
            );
        }
        for dot_ok in [
            "min-1.5:p-4",
            "max-1.5:p-4",
            "@2.5xl:p-4",
            "@min-2.5xl:p-4",
            "@max-2.5xl:p-4",
        ] {
            assert!(
                themed
                    .compile_checked(dot_ok, CapabilityMatrix::CURRENT)
                    .unwrap_or_else(|e| panic!("dot-fallback `{dot_ok}` failed CURRENT: {e:?}"))
                    .is_some()
            );
        }
    }

    // 4. 注释内跨引号隐藏 `}` 保持与 Tailwind `xt()` 相同的解析面，并在 `CURRENT` 词法闭默认拒绝。
    for hidden_brace in [
        r#"[color:/*"*/}/*"*/]"#,
        r#"[--x:/*"*/}/*"*/]"#,
        r#"w-[/*"*/}/*"*/10px]"#,
    ] {
        assert!(
            ds.compile_candidate(hidden_brace).is_some(),
            "`{hidden_brace}` matches Tailwind xt() compile parity"
        );
        assert!(
            ds.compile_checked(hidden_brace, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{hidden_brace}` must fail closed in CURRENT via CSS lexer"
        );
    }
}
