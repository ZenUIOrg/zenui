//! Tailwind CSS 4.3.5 Rust 比较器、前端与 614 条语料全量交叉验证测试。

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

use zenui_css::parser::{ParsedRule, parse_inline_style, parse_stylesheet};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::{CapabilityMatrix, Decl, PropertyId};

use crate::digest::sha256_hex;
use crate::order::{AstNode, Variant, VariantValue, VariantValueKind, natural_compare};
use crate::properties::{TW_PROPERTIES, get_tw_property};
use crate::tables::vectors;
use crate::utility::DesignSystem;

/// 按 `data/extract_vectors.mjs` 注册 `zz-alpha`、`zz-beta` 与全部九个 `probe-*` 工具。
fn prepare_reference_design() -> DesignSystem {
    let mut ds = DesignSystem::new();
    let hover_order = ds.variants().get("hover").expect("hover variant").order;
    ds.register_static_variant("zz-alpha", hover_order);
    ds.register_static_variant("zz-beta", hover_order);

    ds.register_static_utility("probe-123", vec![AstNode::decl("color", "red")]);
    ds.register_static_utility("probe-0123", vec![AstNode::decl("color", "red")]);
    ds.register_static_utility(
        "probe-count",
        vec![
            AstNode::decl("--tw-foo", "1"),
            AstNode::decl("--tw-bar", "2"),
        ],
    );
    ds.register_static_utility("probe-count1", vec![AstNode::decl("--tw-foo", "1")]);
    ds.register_static_utility(
        "probe-empty",
        vec![
            AstNode::empty_decl("--tw-foo"),
            AstNode::decl("color", "red"),
        ],
    );
    ds.register_static_utility(
        "probe-twosort",
        vec![
            AstNode::decl("--tw-sort", "order"),
            AstNode::decl("--tw-sort", "color"),
            AstNode::decl("order", "1"),
        ],
    );
    ds.register_static_utility(
        "probe-seen",
        vec![
            AstNode::decl("--tw-sort", "order"),
            AstNode::decl("order", "1"),
            AstNode::decl("--tw-sort", "color"),
            AstNode::decl("color", "red"),
        ],
    );
    ds.register_static_utility(
        "probe-badsort",
        vec![
            AstNode::decl("--tw-sort", "not-a-property"),
            AstNode::decl("color", "red"),
        ],
    );
    ds.register_static_utility(
        "probe-nested",
        vec![
            AstNode::rule("&:hover", vec![AstNode::decl("color", "red")]),
            AstNode::at_rule(
                "@media",
                "(min-width: 100px)",
                vec![AstNode::rule(
                    "&:focus",
                    vec![
                        AstNode::decl("--tw-sort", "z-index"),
                        AstNode::decl("z-index", "10"),
                    ],
                )],
            ),
        ],
    );
    ds
}

/// 持有描述符解析后的变体（空或新构造的独立实例）。
enum VariantHandle {
    Null,
    Owned(Variant),
}

impl VariantHandle {
    fn as_opt(&self) -> Option<&Variant> {
        match self {
            Self::Null => None,
            Self::Owned(v) => Some(v),
        }
    }
}

fn eval_variant_descriptor(ds: &mut DesignSystem, descriptor: &str) -> Option<Variant> {
    if descriptor == "null" {
        return None;
    }
    if let Some(root) = descriptor
        .strip_prefix("fnull(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return Some(Variant::Functional {
            root: root.to_owned(),
            value: None,
            modifier: None,
        });
    }
    if let Some(body) = descriptor
        .strip_prefix("fnamed(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let (root, val) = body.split_once(',').expect("fnamed(root,val)");
        return Some(Variant::Functional {
            root: root.to_owned(),
            value: Some(VariantValue {
                kind: VariantValueKind::Named,
                value: val.to_owned(),
            }),
            modifier: None,
        });
    }
    let parsed = ds
        .parse_variant(descriptor)
        .unwrap_or_else(|| panic!("variant `{descriptor}` failed to parse"));
    Some(parsed.clone())
}

fn eval_compare_pair(ds: &mut DesignSystem, a_desc: &str, z_desc: &str, group_only: bool) -> i32 {
    // 预解析缓存变体（确保对同一字符串如 hover 走缓存身份，对 fnamed 构造独立实例）。
    let a_is_fresh = a_desc.starts_with("fnull(") || a_desc.starts_with("fnamed(");
    let z_is_fresh = z_desc.starts_with("fnull(") || z_desc.starts_with("fnamed(");
    if !a_is_fresh && a_desc != "null" {
        assert!(ds.parse_variant(a_desc).is_some(), "parse `{a_desc}`");
    }
    if !z_is_fresh && z_desc != "null" && z_desc != "@same" {
        assert!(ds.parse_variant(z_desc).is_some(), "parse `{z_desc}`");
    }

    let owned_a = if a_is_fresh {
        eval_variant_descriptor(ds, a_desc)
    } else {
        None
    };
    let owned_z = if z_is_fresh {
        eval_variant_descriptor(ds, z_desc)
    } else {
        None
    };

    // 单独借用缓存指针以便 `std::ptr::eq` 与 JS 对象引用一致。
    let a_handle = if a_desc == "null" {
        VariantHandle::Null
    } else if let Some(v) = owned_a {
        VariantHandle::Owned(v)
    } else {
        VariantHandle::Owned(
            ds.parse_variant(a_desc)
                .unwrap_or_else(|| panic!("missing `{a_desc}`"))
                .clone(),
        )
    };

    if z_desc == "@same" {
        let a_ref = a_handle.as_opt();
        if group_only {
            return ds
                .variants()
                .compare_breakpoint_variants(a_ref.unwrap(), a_ref.unwrap())
                .expect("group compare")
                .signum();
        }
        return ds.variants().compare(a_ref, a_ref).signum();
    }

    let z_handle = if z_desc == "null" {
        VariantHandle::Null
    } else if let Some(v) = owned_z {
        VariantHandle::Owned(v)
    } else {
        VariantHandle::Owned(
            ds.parse_variant(z_desc)
                .unwrap_or_else(|| panic!("missing `{z_desc}`"))
                .clone(),
        )
    };

    if group_only {
        ds.variants()
            .compare_breakpoint_variants(a_handle.as_opt().unwrap(), z_handle.as_opt().unwrap())
            .expect("group compare")
            .signum()
    } else {
        ds.variants()
            .compare(a_handle.as_opt(), z_handle.as_opt())
            .signum()
    }
}

pub(crate) fn class_sign(ds: &mut DesignSystem, a: &str, z: &str) -> i32 {
    let forward: HashMap<String, Option<usize>> = ds.get_class_order(&[a, z]).into_iter().collect();
    let backward: HashMap<String, Option<usize>> =
        ds.get_class_order(&[z, a]).into_iter().collect();
    let fa = forward[a].unwrap_or_else(|| panic!("`{a}` not recognized as Tailwind candidate"));
    let fz = forward[z].unwrap_or_else(|| panic!("`{z}` not recognized as Tailwind candidate"));
    let back_a = backward[a].unwrap_or_else(|| panic!("`{a}` not recognized on reverse order"));
    let back_z = backward[z].unwrap_or_else(|| panic!("`{z}` not recognized on reverse order"));
    let sign = match fa.cmp(&fz) {
        Ordering::Less => -1,
        Ordering::Greater => 1,
        Ordering::Equal => 0,
    };
    let rev_sign = match back_a.cmp(&back_z) {
        Ordering::Less => -1,
        Ordering::Greater => 1,
        Ordering::Equal => 0,
    };
    assert_ne!(sign, 0, "{a} / {z} should not tie");
    assert_eq!(
        sign, rev_sign,
        "{a} / {z} order must be permutation-invariant"
    );
    sign
}

#[test]
fn passes_all_135_reference_vectors_across_all_8_scopes() {
    let rows = vectors::reference();
    assert_eq!(rows.len(), 135, "expected 135 reference vectors");

    for (idx, row) in rows.iter().enumerate() {
        let mut ds = prepare_reference_design();
        let actual: String = match row.scope {
            "compare" | "breakpoint-compare" => {
                eval_compare_pair(&mut ds, row.a, row.z, false).to_string()
            }
            "breakpoint-variants" => eval_compare_pair(&mut ds, row.a, row.z, true).to_string(),
            "natural-compare" | "rule-sort" => class_sign(&mut ds, row.a, row.z).to_string(),
            "variant-mask" => {
                if row.z == "-" {
                    let order = ds.get_class_order(&[row.a]);
                    match order[0].1 {
                        None => "null".to_owned(),
                        Some(rank) => rank.to_string(),
                    }
                } else {
                    class_sign(&mut ds, row.a, row.z).to_string()
                }
            }
            "property-sort" => {
                let compiled = ds
                    .compile_candidate(row.a)
                    .unwrap_or_else(|| panic!("row {idx}: `{}` failed to compile", row.a));
                let order_str = compiled
                    .property_sort
                    .order
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                format!("order={order_str};count={}", compiled.property_sort.count)
            }
            "variant-rank" => {
                let parsed: Vec<Option<Variant>> = row
                    .a
                    .split(',')
                    .map(|name| {
                        let cand = ds.parse_candidate(name)?;
                        assert_eq!(cand.variants.len(), 1, "{name}: expected 1 variant");
                        Some(cand.variants[0].clone())
                    })
                    .collect();
                let (gen1, map1) = ds.get_variant_order();
                let formatted = parsed
                    .iter()
                    .map(|opt| match opt {
                        None => "-".to_owned(),
                        Some(v) => map1[v].to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                if row.z == "@again" {
                    let (gen2, _) = ds.get_variant_order();
                    assert_eq!(gen1, gen2, "row {idx}: cache hit expected");
                    "same".to_owned()
                } else {
                    formatted
                }
            }
            other => panic!("unexpected scope `{other}`"),
        };

        assert_eq!(
            actual,
            row.expected,
            "reference-vectors.tsv row {} ({} / {} / arm {}) failed for ({}, {})",
            idx + 1,
            row.scope,
            row.key,
            row.arm,
            row.a,
            row.z
        );
    }
}

#[test]
fn passes_all_natural_compare_vectors() {
    for vector in vectors::natural_compare() {
        match vector {
            vectors::NaturalCompare::Pair { a, b, expected } => {
                assert_eq!(
                    natural_compare(a, b).signum(),
                    i32::from(*expected),
                    "natural_compare({a:?}, {b:?})"
                );
            }
            vectors::NaturalCompare::Sort { input, sorted } => {
                let mut actual = input.clone();
                actual.sort_by(|a, b| natural_compare(a, b).cmp(&0));
                assert_eq!(&actual, sorted, "natural sort failed for {input:?}");
            }
        }
    }
}

#[test]
fn passes_all_class_order_vectors() {
    // 对应 packages/tailwindcss/src/sort.test.ts 第 6-14 行的自定义主题。
    let theme_pairs = [
        ("--spacing-1", "0.25rem"),
        ("--spacing-3", "0.75rem"),
        ("--spacing-4", "1rem"),
        ("--color-red-500", "red"),
        ("--color-blue-500", "blue"),
    ];
    for vector in vectors::class_order() {
        let mut ds = DesignSystem::with_theme(&theme_pairs);
        let orders = ds.get_class_order(&vector.input);
        // 稳定排序：未知类（None）排在前面保持原相对顺序，已知类按 Some(rank) 升序。
        let mut sorted = orders.clone();
        sorted.sort_by(|(_, a), (_, b)| match (a, b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(x), Some(y)) => x.cmp(y),
        });
        let actual: Vec<&str> = sorted.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(
            actual, vector.expected,
            "class_order mismatch for {:?}",
            vector.input
        );
    }
}

#[test]
fn cross_validates_all_614_corpus_entries_for_css_parsing_class_order_specificity_and_properties() {
    let raw = include_str!("../corpus/corpus.json");
    let doc: serde_json::Value = serde_json::from_str(raw).expect("valid corpus.json");
    let entries = doc["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 614);

    let mut order_mismatches = Vec::new();
    let mut specificity_mismatches = Vec::new();
    let mut parse_failures = Vec::new();
    let mut property_mismatches = Vec::new();
    let mut important_mismatches = Vec::new();
    let mut value_mismatches = Vec::new();
    let mut compiled_decl_failures = Vec::new();

    for entry in entries {
        let id = entry["id"].as_str().unwrap();

        // 1. 验证 `theme` + `css` 全部通过 `zenui-css`（FullCascade）解析无错。
        let theme_css = entry["theme"].as_str().unwrap_or("");
        let body_css = entry["css"].as_str().unwrap_or("");
        if let Err(err) = parse_stylesheet(theme_css, SelectorProfile::FullCascade) {
            parse_failures.push(format!("{id} (theme): {err}"));
        }
        let parsed_body = match parse_stylesheet(body_css, SelectorProfile::FullCascade) {
            Ok(sheet) => Some(sheet),
            Err(err) => {
                parse_failures.push(format!("{id} (css): {err}"));
                None
            }
        };

        // 2. 验证 `@property --tw-*` 定义全部被 `TW_PROPERTIES` 收录且属性一致。
        if let Some(props) = entry["properties"].as_array() {
            for prop in props {
                let name = prop["name"].as_str().unwrap();
                let syntax = prop["syntax"].as_str().unwrap();
                let inherits = prop["inherits"].as_bool().unwrap();
                let initial_value = prop["initial_value"].as_str();
                if name.starts_with("--tw-") {
                    let def = get_tw_property(name).unwrap_or_else(|| {
                        panic!("{id}: missing @property `{name}` in TW_PROPERTIES")
                    });
                    assert_eq!(def.syntax, syntax, "{id} {name} syntax");
                    assert_eq!(def.inherits, inherits, "{id} {name} inherits");
                    assert_eq!(
                        def.initial_value, initial_value,
                        "{id} {name} initial_value"
                    );
                }
            }
        }

        // 3. 验证 `class_order` 与 Tailwind 4.3.5 `getClassOrder` 100% 一致。
        if let Some(class_order_obj) = entry["class_order"].as_object() {
            let classes: Vec<&str> = class_order_obj.keys().map(String::as_str).collect();
            let mut ds = DesignSystem::new();
            let actual_map: HashMap<String, Option<usize>> =
                ds.get_class_order(&classes).into_iter().collect();

            // 比较任意两类在 `class_order` 中的相对顺序（以及 null 状态）。
            for (&cls, expected_val) in classes.iter().zip(class_order_obj.values()) {
                let actual_opt = actual_map[cls];
                if expected_val.is_null() {
                    if actual_opt.is_some() {
                        order_mismatches
                            .push(format!("{id}: `{cls}` expected null, got {actual_opt:?}"));
                    }
                } else if actual_opt.is_none() {
                    order_mismatches.push(format!(
                        "{id}: `{cls}` expected rank {expected_val}, got None"
                    ));
                }
            }

            let mut expected_ranked: Vec<(&str, u64)> = class_order_obj
                .iter()
                .filter_map(|(k, v)| v.as_u64().map(|r| (k.as_str(), r)))
                .collect();
            expected_ranked.sort_by_key(|&(_, r)| r);

            let mut actual_ranked: Vec<(&str, usize)> = classes
                .iter()
                .filter_map(|&k| actual_map[k].map(|r| (k, r)))
                .collect();
            actual_ranked.sort_by_key(|&(_, r)| r);

            let exp_names: Vec<&str> = expected_ranked.iter().map(|&(k, _)| k).collect();
            let act_names: Vec<&str> = actual_ranked.iter().map(|&(k, _)| k).collect();
            if exp_names != act_names {
                order_mismatches.push(format!(
                    "{id}: expected order {exp_names:?}, got {act_names:?}"
                ));
            }
        }

        // 4. 验证 `zenui-css` 解析出的每条声明都能无损驻留为 `zenui_style::cascade::Decl`，
        //    并且选择器特异性与 Chrome 实测 `entry.specificity` 一致。
        if let Some(sheet) = parsed_body {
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
                            panic!("{id}: Decl::parse_inline failed on `{text}`: {err}")
                        });
                    }
                }
            }
            if let Some(spec_obj) = entry["specificity"].as_object() {
                for (cls, expected_arr) in spec_obj {
                    let expected = [
                        expected_arr[0].as_u64().unwrap() as u16,
                        expected_arr[1].as_u64().unwrap() as u16,
                        expected_arr[2].as_u64().unwrap() as u16,
                    ];
                    let mut found_specs: Vec<[u16; 3]> = Vec::new();
                    for rule in &sheet.rules {
                        if let ParsedRule::Style { selector, .. } = rule {
                            let mut hooks = Vec::new();
                            selector.collect_class_hooks(&mut hooks);
                            if hooks.iter().any(|h| h == cls) {
                                for complex in &selector.selectors {
                                    let mut c_hooks = Vec::new();
                                    complex.collect_class_hooks(&mut c_hooks);
                                    if c_hooks.iter().any(|h| h == cls) {
                                        found_specs.push(complex.specificity().as_array());
                                    }
                                }
                            }
                        }
                    }
                    let max_spec = found_specs.iter().copied().max();
                    if max_spec != Some(expected) {
                        specificity_mismatches.push(format!(
                            "{id}: `{cls}` expected max specificity {expected:?}, parsed {found_specs:?}"
                        ));
                    }
                }
            }

            // 5. 验证每条有效候选通过 `DesignSystem::compile_candidate` 产出的标准 CSS 属性名、
            //    `!important` 与解析后的标准化值与 `corpus.json` 真实 Tailwind 4.3.5 一致。
            if let Some(class_order_obj) = entry["class_order"].as_object() {
                let mut ds = DesignSystem::new();
                for (cls, rank) in class_order_obj {
                    if rank.is_null() {
                        continue;
                    }
                    let mut expected_props = BTreeSet::new();
                    let mut unique_rule_decls: Vec<
                        Vec<(String, bool, zenui_css::value::CssValue)>,
                    > = Vec::new();
                    for rule in &sheet.rules {
                        if let ParsedRule::Style {
                            selector,
                            declarations,
                            ..
                        } = rule
                        {
                            let mut hooks = Vec::new();
                            selector.collect_class_hooks(&mut hooks);
                            if hooks.iter().any(|h| h == cls) {
                                let mut rule_decls = Vec::new();
                                for decl in declarations {
                                    if !decl.property.starts_with("--") {
                                        expected_props.insert(decl.property.clone());
                                        rule_decls.push((
                                            decl.property.clone(),
                                            decl.important,
                                            decl.value.clone(),
                                        ));
                                    }
                                }
                                if !rule_decls.is_empty()
                                    && !unique_rule_decls.contains(&rule_decls)
                                {
                                    unique_rule_decls.push(rule_decls);
                                }
                            }
                        }
                    }
                    let expected_decls: Vec<(String, bool, zenui_css::value::CssValue)> =
                        unique_rule_decls.into_iter().flatten().collect();
                    if expected_props.is_empty() {
                        continue;
                    }
                    let Some(compiled) = ds.compile_candidate(cls) else {
                        property_mismatches
                            .push(format!("{id}: `{cls}` failed to compile in DesignSystem"));
                        continue;
                    };
                    let mut actual_props = BTreeSet::new();
                    let mut actual_decls: Vec<(String, bool, zenui_css::value::CssValue)> =
                        Vec::new();
                    collect_ast_std_properties(&compiled.nodes, &mut actual_props);
                    collect_ast_std_decls(&compiled.nodes, &mut actual_decls);
                    if actual_props != expected_props {
                        property_mismatches.push(format!(
                            "{id}: `{cls}` properties mismatch: expected {expected_props:?}, got {actual_props:?}"
                        ));
                    }
                    let expected_imp: BTreeSet<(String, bool)> = expected_decls
                        .iter()
                        .map(|(p, imp, _)| (p.clone(), *imp))
                        .collect();
                    let actual_imp: BTreeSet<(String, bool)> = actual_decls
                        .iter()
                        .map(|(p, imp, _)| (p.clone(), *imp))
                        .collect();
                    if actual_imp != expected_imp {
                        important_mismatches.push(format!(
                            "{id}: `{cls}` important mismatch: expected {expected_imp:?}, got {actual_imp:?}"
                        ));
                    }
                    // 逐属性核对解析后的语义 AST 顺序与取值；对多声明属性同样核对顺序与重数
                    // （仅允许 `color-mix()` 单声明省略上游 fallback 的既有差异）。
                    for prop in &expected_props {
                        let exp_vals: Vec<&zenui_css::value::CssValue> = expected_decls
                            .iter()
                            .filter(|(p, _, _)| p == prop)
                            .map(|(_, _, v)| v)
                            .collect();
                        let act_vals: Vec<&zenui_css::value::CssValue> = actual_decls
                            .iter()
                            .filter(|(p, _, _)| p == prop)
                            .map(|(_, _, v)| v)
                            .collect();
                        let is_color_mix_fallback_pair = exp_vals.len() == 2
                            && act_vals.len() == 1
                            && matches!(
                                act_vals[0],
                                zenui_css::value::CssValue::Color(
                                    zenui_css::value::CssColor::ColorMix { .. }
                                )
                            )
                            && act_vals[0] == exp_vals[1];
                        if !is_color_mix_fallback_pair && act_vals != exp_vals {
                            value_mismatches.push(format!(
                                "{id}: `{cls}` `{prop}` value mismatch:\n  expected: {exp_vals:?}\n  actual:   {act_vals:?}",
                            ));
                        }
                    }
                    check_ast_decls_parseable(
                        &compiled.nodes,
                        &format!("{id} `{cls}`"),
                        &mut compiled_decl_failures,
                    );
                }
            }
        }
    }

    assert!(
        parse_failures.is_empty(),
        "zenui-css failed to parse {} corpus stylesheets:\n{}",
        parse_failures.len(),
        parse_failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        order_mismatches.is_empty(),
        "{} class_order mismatches against corpus.json:\n{}",
        order_mismatches.len(),
        order_mismatches
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        specificity_mismatches.is_empty(),
        "{} specificity mismatches against corpus.json:\n{}",
        specificity_mismatches.len(),
        specificity_mismatches
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        property_mismatches.is_empty(),
        "{} compiled property mismatches against corpus.json:\n{}",
        property_mismatches.len(),
        property_mismatches
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        important_mismatches.is_empty(),
        "{} compiled !important mismatches against corpus.json:\n{}",
        important_mismatches.len(),
        important_mismatches
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        value_mismatches.is_empty(),
        "{} compiled declaration value mismatches against corpus.json:\n{}",
        value_mismatches.len(),
        value_mismatches
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        compiled_decl_failures.is_empty(),
        "{} compiled declarations failed to parse via zenui-css:\n{}",
        compiled_decl_failures.len(),
        compiled_decl_failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );

    // 验证 TW_PROPERTIES 表按名字严格有序且每条都能转成 PropertyRule。
    for pair in TW_PROPERTIES.windows(2) {
        assert!(
            pair[0].name < pair[1].name,
            "TW_PROPERTIES must stay sorted: {} >= {}",
            pair[0].name,
            pair[1].name
        );
    }
    for def in TW_PROPERTIES {
        let rule = def.to_property_rule();
        assert_eq!(rule.name, def.name);
        assert_eq!(rule.inherits, Some(def.inherits));
    }
}

fn collect_ast_std_properties(nodes: &[AstNode], out: &mut BTreeSet<String>) {
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(_),
                ..
            } => {
                if !property.starts_with("--") {
                    out.insert(property.clone());
                }
            }
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => collect_ast_std_properties(nodes, out),
            AstNode::Declaration { value: None, .. } => {}
        }
    }
}

fn collect_ast_std_decls(
    nodes: &[AstNode],
    out: &mut Vec<(String, bool, zenui_css::value::CssValue)>,
) {
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } => {
                if !property.starts_with("--")
                    && let Ok(parsed) = parse_inline_style(&format!("{property}: {val}"))
                    && let Some(decl) = parsed.into_iter().next()
                {
                    out.push((property.clone(), *important, decl.value));
                }
            }
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => collect_ast_std_decls(nodes, out),
            AstNode::Declaration { value: None, .. } => {}
        }
    }
}

fn check_ast_decls_parseable(nodes: &[AstNode], ctx: &str, failures: &mut Vec<String>) {
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(val),
                ..
            } => {
                if property == "--tw-sort" {
                    continue;
                }
                let text = format!("{property}: {val}");
                match parse_inline_style(&text) {
                    Ok(parsed) if parsed.len() == 1 => {}
                    Ok(parsed) => failures.push(format!(
                        "{ctx}: `{text}` parsed into {} declarations",
                        parsed.len()
                    )),
                    Err(err) => failures.push(format!("{ctx}: `{text}` parse error: {err}")),
                }
            }
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => check_ast_decls_parseable(nodes, ctx, failures),
            AstNode::Declaration { value: None, .. } => {}
        }
    }
}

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
        find_decl(&compiled.nodes, prop)
            .unwrap_or_else(|| panic!("candidate `{cand}` missing `{prop}`: {:?}", compiled.nodes))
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
        ("--breakpoint-tablet", "var(--bp)"),
        ("--breakpoint-bad", "bogus"),
        ("--container-md", "bogus"),
        ("--container-box", "10cqw"),
    ]);
    for cand in [
        "sm:p-4",
        "min-sm:p-4",
        "tablet:p-4",
        "min-tablet:p-4",
        "max-tablet:p-4",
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
