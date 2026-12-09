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
                        Decl::try_from_parsed(decl).unwrap_or_else(|err| {
                            panic!(
                                "{id}: Decl::try_from_parsed failed on `{}`: {err}",
                                decl.property
                            )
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
    assert!(
        manifest["browser"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "raw-css-manifest.json must pin a non-empty browser version"
    );
    assert!(
        manifest["node"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "raw-css-manifest.json must pin a non-empty node version"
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
                    .check_sheet(&sheet)
                    .unwrap_or_else(|err| panic!("{id}.{field} rejected: {err}"));
                for rule in &sheet.rules {
                    if let ParsedRule::Style { declarations, .. } = rule {
                        for decl in declarations {
                            Decl::try_from_parsed(decl).unwrap_or_else(|err| {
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
                .check_sheet(&sheet)
                .unwrap_or_else(|err| panic!("{id}.components_css[{idx}] rejected: {err}"));
            for rule in &sheet.rules {
                if let ParsedRule::Style { declarations, .. } = rule {
                    for decl in declarations {
                        Decl::try_from_parsed(decl).unwrap_or_else(|err| {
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
            for decl in &decls {
                matrix
                    .check_declaration(decl)
                    .unwrap_or_else(|err| panic!("{id}.inline_style rejected: {err}"));
                Decl::try_from_parsed(decl)
                    .unwrap_or_else(|err| panic!("{id}.inline_style Decl intern failed: {err}"));
            }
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
        let _ = Decl::try_from_parsed(&parsed[0])
            .unwrap_or_else(|e| panic!("adopted preflight `{decl_text}` failed to intern: {e}"));
    }
}

#[test]
fn round8_variant_identity_paren_hints_supports_comments_and_tw_slots() {
    use zenui_style::cascade::CapabilityStatus;

    let mut ds = DesignSystem::new();

    // 1. 归一化等价的不同任意变体保留各自实例名次（与 Tailwind 4.3.5 `getClassOrder` 一致）。
    let b = "[@media(width>=calc(100%-1rem))]";
    let a = "[@media(width>=calc(100%_-_1rem))]";
    let x = format!("{b}:{a}:p-4");
    let y = format!("{b}:p-4");
    let order_xy = ds.get_class_order(&[&x, &y]);
    assert_eq!(order_xy[0].1, Some(1), "multi-variant `{x}` must rank 1");
    assert_eq!(order_xy[1].1, Some(0), "single-variant `{y}` must rank 0");
    let (_, by_raw) = ds.get_variant_order_by_raw();
    assert_ne!(by_raw[b], by_raw[a]);

    // 2. `(type:--var)` 简写与多声明 `transition-[time:var(--x)]` 显式数据类型门禁。
    for mismatched in [
        "p-(color:--x)",
        "w-(time:--x)",
        "duration-(color:--x)",
        "opacity-(color:--x)",
        "rotate-(color:--x)",
        "scale-x-(length:--x)",
        "translate-x-(color:--x)",
        "z-(color:--x)",
        "rounded-(color:--x)",
        "p-(bogus:--x)",
        "transition-[time:var(--x)]",
        "transition-(time:--x)",
    ] {
        assert!(
            matches!(
                ds.compile_checked(mismatched, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{mismatched}` must be rejected by data-type check in CURRENT"
        );
        assert!(
            ds.compile_checked(mismatched, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{mismatched}` must keep Tailwind 4.3.5 parity in FULL_CASCADE"
        );
    }
    for matched in [
        "p-(length:--x)",
        "w-(percentage:--x)",
        "w-[length:calc(1px_+_2px)]",
        "duration-(time:--x)",
        "translate-x-(length:--x)",
        "scale-x-(number:--x)",
        "transition-[var(--x)]",
        "transition-(--x)",
    ] {
        assert!(
            ds.compile_checked(matched, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{matched}` should pass CURRENT"
        );
    }

    // 3. 单轴 `--tw-translate-*` / `--tw-scale-*` 拒绝 `none`，但独立 `translate-none`/`scale-none` 保持放行。
    for bad_none in [
        "translate-x-[none]",
        "translate-y-[none]",
        "translate-[none]",
        "scale-x-[none]",
        "scale-y-[none]",
        "[--tw-translate-x:none]",
        "[--tw-scale-x:none]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_none, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_none}` must be rejected in CURRENT"
        );
    }
    for ok_none in ["translate-none", "scale-none"] {
        assert!(
            ds.compile_checked(ok_none, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some()
        );
    }

    // 4. 被 S01 工具通过 `var()` 消费的 `--tw-*` 槽位在直接写入时按目标属性门禁校验。
    for (slot_cls, expected_step) in [
        ("[--tw-border-style:dashed]", "S03"),
        ("[--tw-outline-style:dashed]", "S03"),
        ("[--tw-ease:steps(4,end)]", "S06"),
    ] {
        let err = ds
            .compile_checked(slot_cls, CapabilityMatrix::CURRENT)
            .unwrap_err();
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step, .. } if step == expected_step),
            "`{slot_cls}` should be Deferred({expected_step}), got {:?}",
            err.status
        );
    }
    for invalid_slot in [
        "[--tw-outline-style:solid_solid]",
        "[--tw-duration:bogus]",
        "[--tw-font-weight:bogus]",
    ] {
        assert!(matches!(
            ds.compile_checked(invalid_slot, CapabilityMatrix::CURRENT)
                .unwrap_err()
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
    }

    // 5. 注释分隔 `@supports` 变体不产生假阳性/假阴性，且畸形 `nth-[n-1_2]` 被拒绝。
    for inactive in [
        "supports-[display:fl/*x*/ex]:p-4",
        "supports-[padding:1/*x*/px]:p-4",
        "[@supports_(display:fl/*x*/ex)]:p-4",
        "[@supports_selector(vi/*x*/ew)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(inactive, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            compiled.nodes.is_empty(),
            "`{inactive}` must be pruned as inactive in CURRENT"
        );
    }
    let active_border = ds
        .compile_checked(
            "[@supports_(border:1px/*x*/solid/*x*/red)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(!active_border.nodes.is_empty());

    for bad_nth in ["nth-[n-1_2]:p-4", "nth-[2n-1_2]:p-4", "nth-[-/*c*/3]:p-4"] {
        assert!(
            matches!(
                ds.compile_checked(bad_nth, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_nth}` must be rejected"
        );
    }

    // 6. Round-9：`before:content-none` AST 与 Tailwind 4.3.5 一致，引号/转义括号与伴随默认声明无法绕过
    //    数据类型门禁，科学计数法转义维度与自定义属性顶层 `!` 在 `@supports` 变体中被静态裁剪。
    let before_none = ds.compile_candidate("before:content-none").unwrap();
    let before_none_decls: Vec<(&str, Option<&str>)> = before_none
        .nodes
        .iter()
        .filter_map(|n| match n {
            AstNode::Declaration {
                property, value, ..
            } => Some((property.as_str(), value.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        before_none_decls,
        vec![
            ("content", Some("var(--tw-content)")),
            ("--tw-content", Some("none")),
            ("content", Some("none")),
        ]
    );
    let before_val = ds.compile_candidate("before:content-['x']").unwrap();
    let before_val_contents = before_val
        .nodes
        .iter()
        .filter(|n| matches!(n, AstNode::Declaration { property, .. } if property == "content"))
        .count();
    assert_eq!(before_val_contents, 1);

    for bypass in [
        r#"p-[color:var(--x,"]")]"#,
        r#"p-[color:var(--x,'a]b')]"#,
        r#"p-[color:var(--x,"[")]"#,
        r#"p-[color:var(--x,"-[")]"#,
        r#"p-[color:var(--x,_\])]"#,
        "transition-(time:--default-transition-duration)",
        "transition-[time:var(--default-transition-duration)]",
        "transition-(easing-function:--default-transition-timing-function)",
        "transition-[time:var(--tw-duration,_var(--default-transition-duration))]",
        "translate-x-[color:var(--tw-translate-y)]",
        "scale-x-[length:var(--tw-scale-y)]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bypass, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bypass}` must be rejected in CURRENT"
        );
    }
    assert!(
        ds.compile_checked(
            "border-[time:var(--tw-border-style)]",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_none()
    );

    for pruned_r9 in [
        r"supports-[opacity:0\65_0]:p-4",
        r"[@supports_(padding:1\65_1px)]:p-4",
        "supports-[--x:1_!_bogus]:p-4",
        "supports-[--x:1_!important_bogus]:p-4",
    ] {
        let compiled = ds
            .compile_checked(pruned_r9, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            compiled.nodes.is_empty(),
            "`{pruned_r9}` must be statically pruned in CURRENT"
        );
    }

    // 7. Round-10：`transition-[--]` 延后至 S06；`object-[length:var(--x)]` 在 S01 中被拒绝。
    assert!(matches!(
        ds.compile_checked("transition-[--]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        ds.compile_checked("object-[length:var(--x)]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(
        ds.compile_checked("object-[position:var(--x)]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );

    // 8. Round-11：拒绝任意值/内部槽尾部 `;` 与内嵌 `!important`；收紧数据类型提示；
    // `@starting-style` 注释前奏按词法判空；全量 `--tw-*` 槽穷举拦截；变体缓存饱和闭默认。
    for smuggled in [
        "p-[10px;]",
        "p-[10px!important]",
        "[--x:1;]",
        "[--x:1!important]",
        "duration-[150ms;]",
        "duration-[150ms!important]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(smuggled, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{smuggled}` must be Unsupported"
        );
    }
    for valid_imp in ["p-4!", "p-[10px]!", "duration-[150ms]!", "[--x:1]!"] {
        assert!(
            ds.compile_checked(valid_imp, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{valid_imp}` should compile cleanly"
        );
    }

    for bad_hint in [
        "z-[number:var(--z)]",
        "z-[custom-ident:var(--z)]",
        "col-start-[custom-ident:var(--c)]",
        "border-[number:var(--w)]",
        "outline-[number:var(--w)]",
        "flex-[length:var(--f)]",
        "flex-[percentage:var(--f)]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_hint, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_hint}` must be Unsupported in CURRENT"
        );
    }
    for ok_hint in [
        "z-[integer:var(--z)]",
        "border-[line-width:var(--w)]",
        "flex-[number:var(--f)]",
    ] {
        assert!(
            ds.compile_checked(ok_hint, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_hint}` should be accepted in CURRENT"
        );
    }

    assert!(matches!(
        ds.compile_checked("[@starting-style/*note*/]:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[@starting-style_screen]:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 全量 79 个 `TW_PROPERTIES` 槽位均由 `check_tailwind_internal_prop` 显式分类，禁止落入未分类默认放行分支。
    for def in crate::properties::TW_PROPERTIES {
        let probe_val = def.initial_value.unwrap_or("1px");
        let res = crate::utility_capability_slots::check_tailwind_internal_prop(
            def.name,
            probe_val,
            CapabilityMatrix::CURRENT,
        );
        assert!(
            !matches!(res, Ok(false)),
            "Tailwind internal property `{}` fell through unclassified",
            def.name
        );
    }
    assert!(matches!(
        ds.compile_checked("[--tw-saturate:50%]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S05", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[--tw-backdrop-blur:4px]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S09", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[--tw-content:'x']", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[--tw-ordinal:ordinal]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    for unsupported_tw_slot in [
        "[--tw-translate-z:4px]",
        "[--tw-rotate-x:45deg]",
        "[--tw-pan-x:pan-x]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(unsupported_tw_slot, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{unsupported_tw_slot}` must be Unsupported in CURRENT"
        );
    }

    // 变体缓存达到容量上限时，新未缓存变体闭默认返回 `None`，不会静默丢失变体位掩码并改写级联排序。
    let mut capped = DesignSystem::new();
    capped.set_variant_cache_limit_for_test(2);
    assert!(capped.parse_variant("hover").is_some());
    assert!(capped.parse_variant("focus").is_some());
    assert!(capped.parse_variant("active").is_none());
    assert!(capped.compile_candidate("active:p-4").is_none());
    assert!(capped.compile_candidate("[&>.a]:p-4").is_none());
    let order = capped.get_class_order(&["p-4", "hover:p-4", "focus:p-4", "active:p-4"]);
    assert_eq!(order[0].1, Some(0));
    assert!(order[1].1.is_some());
    assert!(order[2].1.is_some());
    assert_eq!(order[3].1, None);

    // 9. Round-12：`--tw-sort` 不再绕过分号/`!important` 门禁；`aspect-*`/`flex-*` 放行 `var()`/`calc()`；
    // `<integer>` 严格记号校验；`--tw-scale-z` 与自定义属性任意 `<declaration-value>` 边界覆盖。
    for bad_sort in [
        "[--tw-sort:1;]",
        "[--tw-sort:1;display:inline-flex]",
        "[--tw-sort:1!important]",
        "z-[2.0]",
        "[--tw-scale-z:bogus]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_sort, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_sort}` must be Unsupported in CURRENT"
        );
    }
    for ok_r12 in [
        "[--tw-sort:size]",
        "size-4",
        "scale-50",
        "aspect-[var(--w)/var(--h)]",
        "aspect-[calc(16)/9]",
        "flex-[calc(1+1)]",
        "flex-[number:calc(1+1)]",
        "[--tokens:{color:red;}]",
        "[--token:@foo]",
    ] {
        assert!(
            ds.compile_checked(ok_r12, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_r12}` should compile cleanly in CURRENT"
        );
    }
}
