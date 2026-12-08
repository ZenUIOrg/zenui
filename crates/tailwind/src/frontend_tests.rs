//! Tailwind CSS 4.3.5 Rust 比较器、前端与 614 条语料全量交叉验证测试。

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

use zenui_css::parser::{ParsedRule, parse_inline_style, parse_stylesheet};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::{CapabilityMatrix, CapabilityStatus, Decl};

use crate::candidate::decode_arbitrary_value;
use crate::digest::sha256_hex;

use crate::order::{
    AstNode, Variant, VariantMask, VariantValue, VariantValueKind, natural_compare,
};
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

fn class_sign(ds: &mut DesignSystem, a: &str, z: &str) -> i32 {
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

            // 5. 验证每条有效候选通过 `DesignSystem::compile_candidate` 产出的标准 CSS 属性名集合
            //    与 `corpus.json` 真实 Tailwind 4.3.5 产出的标准属性名集合一致。
            if let Some(class_order_obj) = entry["class_order"].as_object() {
                let mut ds = DesignSystem::new();
                for (cls, rank) in class_order_obj {
                    if rank.is_null() {
                        continue;
                    }
                    let mut expected_props = BTreeSet::new();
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
                                for decl in declarations {
                                    if !decl.property.starts_with("--") {
                                        expected_props.insert(decl.property.clone());
                                    }
                                }
                            }
                        }
                    }
                    if expected_props.is_empty() {
                        continue;
                    }
                    let Some(compiled) = ds.compile_candidate(cls) else {
                        property_mismatches
                            .push(format!("{id}: `{cls}` failed to compile in DesignSystem"));
                        continue;
                    };
                    let mut actual_props = BTreeSet::new();
                    collect_ast_std_properties(&compiled.nodes, &mut actual_props);
                    if actual_props != expected_props {
                        property_mismatches.push(format!(
                            "{id}: `{cls}` properties mismatch: expected {expected_props:?}, got {actual_props:?}"
                        ));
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
fn capability_matrix_gates_tailwind_utilities_honestly_for_s01() {
    let mut ds = DesignSystem::new();

    // S01 当前可绘制/布局的工具应顺利通过 CapabilityMatrix::CURRENT。
    for ok_cls in [
        "flex",
        "grid",
        "p-4",
        "px-2",
        "gap-4",
        "bg-blue-500",
        "bg-red-500/50",
        "text-sm",
        "text-red-500",
        "hover:bg-blue-500",
        "dark:p-2",
        "rounded-lg",
        "border",
        "opacity-50",
        "@container",
        "@container/card",
        "@container-size",
        "transition-transform",
        "transition-shadow",
        "has-[:checked]:text-blue-500",
        "h-[calc(100%-1rem)]",
        "w-[min(100%-1rem,40rem)]",
        "nth-[2n+1]:p-4",
        "min-[40rem]:p-4",
        "@[30rem]/card:p-4",
        "supports-[display:flex]:p-4",
        "data-[state=open]:p-4",
        "aria-[sort=ascending]:p-4",
        "not-md:p-4",
        "not-dark:p-4",
        "not-hover:p-4",
        "not-has-[:checked]:p-4",
        "duration-[1s]",
        "ease-[cubic-bezier(0.4,0,0.2,1)]",
        "rotate-[45deg]",
        "scale-x-50",
        "scale-[1.2]",
        "translate-x-full",
        "text-lg/none",
        "text-lg/[1.5]",
        "text-[2rem]/[1.5]",
        "font-[700]",
        "[color:red]/50",
        "[--sheen:oklch(1_0_0/0.35)]",
        "[box-shadow:0_2px_4px_#000]",
    ] {
        let compiled = ds
            .compile_checked(ok_cls, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|err| panic!("S01 utility `{ok_cls}` unexpectedly rejected: {err}"));
        assert!(compiled.is_some(), "`{ok_cls}` should compile");
    }

    // 延后步骤项在 CURRENT 中必须返回对应步骤编号（S02–S09），在 FULL_CASCADE 中放行。
    let deferred = [
        ("m-4", "S02"),
        ("block", "S02"),
        ("w-min", "S02"),
        ("flex-auto", "S02"),
        ("font-sans", "S02"),
        ("[color-scheme:dark]", "S02"),
        ("shadow-sm", "S03"),
        ("before:content-['x']", "S03"),
        ("placeholder-red-500", "S03"),
        ("[&::before]:p-4", "S03"),
        ("skew-x-6", "S03"),
        ("skew-y-12", "S03"),
        ("overline", "S03"),
        ("[background:url(https://example.com/a_b.png)]", "S03"),
        ("[background:red_no-repeat]", "S03"),
        ("[border-radius:4px_8px]", "S03"),
        ("[text-decoration:underline_dashed_red]", "S03"),
        ("[box-shadow:inset_0_2px_4px_#000]", "S03"),
        ("[forced-color-adjust:none]", "S03"),
        ("blur-sm", "S05"),
        ("starting:opacity-0", "S06"),
        ("[@starting-style]:opacity-0", "S06"),
        ("transition-[width]", "S06"),
        ("[transition:150ms_ease]", "S06"),
        ("delay-100", "S06"),
        ("delay-[250ms]", "S06"),
        ("text-balance", "S08"),
        ("text-justify", "S08"),
        ("backdrop-blur-sm", "S09"),
        ("[backdrop-filter:blur(8px]", "S09"),
    ];
    for (cls, expected_step) in deferred {
        let err = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .expect_err(&format!("expected `{cls}` to be deferred in S01"));
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step, .. } if step == expected_step),
            "`{cls}` should be Deferred({expected_step}), got {:?}",
            err.status
        );
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{cls}` should pass FULL_CASCADE"
        );
    }

    // 永久不支持或畸形输入必须闭默认拒绝（fail-closed）并给出建议。
    let unsupported = [
        "inline-flex",
        "cursor-wait",
        "cursor-move",
        "cursor-auto",
        "[&::marker]:p-4",
        "[&:visited]:p-4",
        "[&:popover-open]:p-4",
        "has-[:has(.a)]:p-4",
        "has-has-[:checked]:p-4",
        "has-has-checked:p-4",
        "has-not-has-checked:p-4",
        "not-group-hover:p-4",
        "not-peer-checked:p-4",
        "not-in-focus:p-4",
        "has-group-hover:p-4",
        "has-peer-checked:p-4",
        "has-*:p-4",
        "not-*:p-4",
        "[&:has(.a_.b)]:p-4",
        "[&:has(view_>_text)]:p-4",
        "not-[.a_.b]:p-4",
        "nth-[bogus]:p-4",
        "nth-[2n_1]:p-4",
        "nth-[2n+1):hover]:p-4",
        "min-[red]:p-4",
        "@[red]:p-4",
        "supports-[display:]:p-4",
        "data-[a|=b]:p-4",
        "data-[x][y]:p-4",
        "inverted-colors:p-4",
        "noscript:p-4",
        "[@media(width>=red)]:p-4",
        "bg-red-500/[foo]",
        "[width:red]",
        "[color:NaNpx]",
        "[color:;]",
        "[color:rgb(1,2]",
        "[color:red;filter:blur(4px)]",
    ];
    for cls in unsupported {
        let err = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .expect_err(&format!("expected `{cls}` to be rejected in S01"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{cls}` should be Unsupported, got {:?}",
            err.status
        );
        assert!(err.suggestion().is_some(), "`{cls}` must give a suggestion");
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{cls}` should pass FULL_CASCADE"
        );
    }
}

#[test]
fn regression_tests_for_ordering_parsing_utilities_and_settings_card() {
    // 1. natural_compare 在超过 IEEE-754 f64 53 位尾数精度时与 JS `Number(a) - Number(b)` 对齐。
    assert_eq!(
        natural_compare("100000000000000000000", "99999999999999999999").signum(),
        -1
    );

    // 2. get_variant_order 在非反对称修饰符对与同值断点复合变体上保持严格弱序、不 panic 且确定性。
    let mut ds = DesignSystem::new();
    let _ = ds.parse_variant("group-hover/foo");
    let _ = ds.parse_variant("group-hover/[foo]");
    let _ = ds.parse_variant("group-md/foo");
    let _ = ds.parse_variant("group-min-md/foo");
    let (gen1, order1) = ds.get_variant_order();
    assert!(order1.len() >= 4);
    let (gen2, _) = ds.get_variant_order();
    assert_eq!(gen1, gen2, "repeated get_variant_order must hit cache");
    ds.register_static_variant("custom-v", 10);
    let (gen3, _) = ds.get_variant_order();
    assert_ne!(
        gen1, gen3,
        "register_static_variant must invalidate cached variant order"
    );

    // 3. VariantMask 高于 63 位（多字）比较单调有序。
    let mut m0 = VariantMask::empty();
    m0.set_bit(0);
    let mut m63 = VariantMask::empty();
    m63.set_bit(63);
    let mut m64 = VariantMask::empty();
    m64.set_bit(64);
    let mut m130 = VariantMask::empty();
    m130.set_bit(130);
    assert!(VariantMask::empty() < m0);
    assert!(m0 < m63);
    assert!(m63 < m64);
    assert!(m64 < m130);

    // 4. 自定义主题断点同步刷新注册表：自定义 `--breakpoint-tablet` 可编译，被移除的默认 `md:` 被拒。
    let mut custom_ds =
        DesignSystem::with_theme(&[("--breakpoint-tablet", "50rem"), ("--spacing", "0.25rem")]);
    assert!(custom_ds.compile_candidate("tablet:p-4").is_some());
    assert!(custom_ds.compile_candidate("md:p-4").is_none());

    // 5. 空后缀与非法混合模式必须返回 None。
    let mut ds = DesignSystem::new();
    for invalid in [
        "border-",
        "border-t-",
        "z-",
        "order-",
        "opacity-",
        "rotate-",
        "ring-",
        "ring-offset-",
        "outline-",
        "outline-offset-",
        "grid-cols-",
        "grid-rows-",
        "col-span-",
        "row-span-",
        "columns-",
        "duration-",
        "delay-",
        "scale-",
        "brightness-",
        "contrast-",
        "saturate-",
        "hue-rotate-",
        "skew-x-",
        "skew-y-",
        "line-clamp-",
        "decoration-",
        "underline-offset-",
        "stroke-",
        "mix-blend-bogus",
        "bg-blend-bogus",
        "bg-blend-plus-darker",
        "bg-blend-plus-lighter",
        "bg-[linear-gradient(red,blue)]/50",
        "bg-[url(foo.png)]/50",
        "border-[2px]/50",
        "outline-[2px]/50",
        "ring-[2px]/50",
        "stroke-[2px]/50",
        "decoration-[3px]/50",
        "w-1/00",
        "p-(--)",
        "p-(--a)(--b)",
        "w-none",
        "size-screen",
        "[_]:p-4",
        "data-[x]::before:p-4",
        "bg-red-500/bogus",
        "bg-red-500/[_]",
        "shadow-sm/bogus",
        "text-lg/bogus",
        "text-[2rem]/bogus",
        "has-checked/foo:p-4",
        "not-hover/foo:p-4",
        "in-focus/foo:p-4",
        "rotate-1.5",
    ] {
        assert!(
            ds.compile_candidate(invalid).is_none(),
            "`{invalid}` must not compile"
        );
    }

    // 6. 变体栈深度与复合嵌套深度上限防止病态输入（且缓存命中与失败均不绕过/污染深度限制）。
    let too_many_variants = format!("{}p-4", "hover:".repeat(65));
    assert!(ds.compile_candidate(&too_many_variants).is_none());
    let max_compound = format!("{}hover:p-4", "in-".repeat(16));
    let over_compound = format!("{}hover:p-4", "in-".repeat(17));
    assert!(ds.compile_candidate(&max_compound).is_some());
    assert!(
        ds.compile_candidate(&over_compound).is_none(),
        "cached inner compound variant must not defeat MAX_COMPOUND_DEPTH"
    );
    let mut fresh_ds = DesignSystem::new();
    assert!(fresh_ds.compile_candidate(&over_compound).is_none());
    assert!(
        fresh_ds.compile_candidate(&max_compound).is_some(),
        "failed deep compound parse must not poison inner variant cache"
    );
    assert!(fresh_ds.compile_candidate("hover:p-4").is_some());

    // 6b. 负向与冲突正向缓存项在 register_static_variant 后均应清除，避免返回陈旧变体。
    assert!(fresh_ds.parse_variant("late-variant").is_none());
    fresh_ds.register_static_variant("late-variant", 10);
    assert!(fresh_ds.parse_variant("late-variant").is_some());
    assert!(fresh_ds.compile_candidate("in-late-variant:p-4").is_some());
    assert!(matches!(
        fresh_ds.parse_variant("data-foo"),
        Some(Variant::Functional { root, .. }) if root == "data"
    ));
    fresh_ds.register_static_variant("data-foo", 10);
    assert!(matches!(
        fresh_ds.parse_variant("data-foo"),
        Some(Variant::Static { root }) if root == "data-foo"
    ));

    // 6c. 多字节 UTF-8 紧邻 `(` 时解码不得 panic。
    assert_eq!(decode_arbitrary_value("中文(1)"), "中文(1)");
    assert!(ds.compile_candidate("content-[中文(1)]").is_some());
    assert!(ds.compile_candidate("[--label:中文(x)]").is_some());

    // 7. 尺寸轴向、数据类型提示、下划线解码、透明度与阴影/渐变精确展开。
    let decl_val = |ds: &mut DesignSystem, cls: &str, prop: &str| -> String {
        let compiled = ds
            .compile_candidate(cls)
            .unwrap_or_else(|| panic!("`{cls}` failed to compile"));
        compiled
            .nodes
            .iter()
            .find_map(|n| match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == prop => Some(v.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{cls}` missing `{prop}` in {:?}", compiled.nodes))
    };
    assert_eq!(decl_val(&mut ds, "w-screen", "width"), "100vw");
    assert_eq!(decl_val(&mut ds, "h-screen", "height"), "100vh");
    assert_eq!(decl_val(&mut ds, "min-h-screen", "min-height"), "100vh");
    assert_eq!(decl_val(&mut ds, "max-w-none", "max-width"), "none");
    assert_eq!(
        decl_val(&mut ds, "text-[length:var(--my-fs)]", "font-size"),
        "var(--my-fs)"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-[color:red]", "background-color"),
        "red"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-[url(a_b.png)]", "background-image"),
        "url(a_b.png)"
    );
    assert_eq!(
        decl_val(&mut ds, "p-[var(--my_var)]", "padding"),
        "var(--my_var)"
    );
    assert_eq!(
        decl_val(&mut ds, "p-[var(--my_var,1px_2px)]", "padding"),
        "var(--my_var,1px 2px)"
    );
    assert_eq!(decl_val(&mut ds, "border-[3px]", "border-width"), "3px");
    assert_eq!(decl_val(&mut ds, "outline-[3px]", "outline-width"), "3px");
    assert_eq!(decl_val(&mut ds, "stroke-[3px]", "stroke-width"), "3px");
    assert_eq!(
        decl_val(&mut ds, "decoration-[3px]", "text-decoration-thickness"),
        "3px"
    );
    assert_eq!(decl_val(&mut ds, "text-[color:0]", "color"), "0");
    assert_eq!(decl_val(&mut ds, "text-[NaNpx]", "color"), "NaNpx");
    assert_eq!(decl_val(&mut ds, "text-lg/none", "line-height"), "1");
    assert_eq!(decl_val(&mut ds, "text-lg/[1.5]", "line-height"), "1.5");
    assert_eq!(decl_val(&mut ds, "text-[2rem]/[1.5]", "line-height"), "1.5");
    assert_eq!(decl_val(&mut ds, "font-[700]", "font-weight"), "700");
    assert_eq!(decl_val(&mut ds, "font-[number:700]", "font-weight"), "700");
    assert_eq!(decl_val(&mut ds, "font-[Inter]", "font-family"), "Inter");
    assert_eq!(
        decl_val(&mut ds, "via-blue-500", "--tw-gradient-stops"),
        "var(--tw-gradient-via-stops)"
    );
    assert_eq!(
        decl_val(&mut ds, "[color:red]/50", "color"),
        "color-mix(in oklab, red 50%, transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "duration-[1s]", "transition-duration"),
        "1s"
    );
    assert_eq!(
        decl_val(&mut ds, "delay-[250ms]", "transition-delay"),
        "250ms"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "ease-[cubic-bezier(0.4,0,0.2,1)]",
            "transition-timing-function"
        ),
        "cubic-bezier(0.4,0,0.2,1)"
    );
    assert_eq!(decl_val(&mut ds, "rotate-[45deg]", "rotate"), "45deg");
    assert_eq!(decl_val(&mut ds, "scale-x-50", "--tw-scale-x"), "50%");
    assert_eq!(decl_val(&mut ds, "scale-[1.2]", "scale"), "1.2");
    assert_eq!(
        decl_val(&mut ds, "translate-x-full", "--tw-translate-x"),
        "100%"
    );
    assert_eq!(
        decl_val(&mut ds, "-translate-y-full", "--tw-translate-y"),
        "calc(100% * -1)"
    );
    // `before:` 自动注入 `content: var(--tw-content)`，使 `before:p-4` 排在 `before:content-['x']` 之前。
    assert_eq!(
        class_sign(&mut ds, "before:p-4", "before:content-['x']"),
        -1
    );
    assert_eq!(
        decl_val(&mut ds, "text-shadow-[0_2px_4px_#000]", "text-shadow"),
        "0 2px 4px var(--tw-text-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(&mut ds, "@container-size", "container-type"),
        "size"
    );
    assert_eq!(
        decl_val(&mut ds, "h-[calc(100%-1rem)]", "height"),
        "calc(100% - 1rem)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(100%+1rem)]", "width"),
        "calc(100% + 1rem)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(-1rem+2px)]", "width"),
        "calc(-1rem + 2px)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(1e-3+2px)]", "width"),
        "calc(1e-3 + 2px)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(100%-var(--x))]", "width"),
        "calc(100% - var(--x))"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[min(100%-1rem,40rem)]", "width"),
        "min(100% - 1rem, 40rem)"
    );
    assert!(
        decl_val(&mut ds, "ring-[3px]", "--tw-ring-shadow").contains("calc(3px + "),
        "ring-[3px] should emit ring width"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-[0_4px_12px_#000]", "--tw-shadow"),
        "0 4px 12px var(--tw-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-sm/50", "--tw-shadow-alpha"),
        "50%"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-sm", "--tw-shadow"),
        "0 1px 3px 0 var(--tw-shadow-color, rgb(0 0 0 / 0.1)), 0 1px 2px -1px var(--tw-shadow-color, rgb(0 0 0 / 0.1))"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-red-500", "--tw-shadow-color"),
        "color-mix(in oklab, var(--color-red-500) var(--tw-shadow-alpha), transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "text-shadow-sm", "text-shadow"),
        "0px 1px 0px var(--tw-text-shadow-color, rgb(0 0 0 / 0.075)), 0px 1px 1px var(--tw-text-shadow-color, rgb(0 0 0 / 0.075)), 0px 2px 2px var(--tw-text-shadow-color, rgb(0 0 0 / 0.075))"
    );
    assert_eq!(
        decl_val(&mut ds, "drop-shadow-md", "--tw-drop-shadow-size"),
        "drop-shadow(0 3px 3px var(--tw-drop-shadow-color, rgb(0 0 0 / 0.12)))"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[0.31]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) 31%, transparent)"
    );
    for opaque in ["bg-red-500/100", "bg-red-500/[1]", "bg-red-500/[100%]"] {
        assert_eq!(
            decl_val(&mut ds, opaque, "background-color"),
            "var(--color-red-500)",
            "`{opaque}` must short-circuit 100% opacity"
        );
    }
    assert_eq!(
        decl_val(&mut ds, "bg-radial", "--tw-gradient-position"),
        "in oklab"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-radial", "background-image"),
        "radial-gradient(var(--tw-gradient-stops))"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-conic", "--tw-gradient-position"),
        "in oklab"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-conic", "background-image"),
        "conic-gradient(var(--tw-gradient-stops))"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "bg-linear-[90deg,transparent,var(--sheen),transparent]",
            "--tw-gradient-position"
        ),
        "90deg,transparent,var(--sheen),transparent"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "bg-linear-[90deg,transparent,var(--sheen),transparent]",
            "background-image"
        ),
        "linear-gradient(var(--tw-gradient-stops,90deg,transparent,var(--sheen),transparent))"
    );

    // 8. 端到端编译 `SettingsCard`（完整语义主题覆盖 + 全部工具类）。
    let mut settings_ds = DesignSystem::with_theme_overrides(&[
        ("--color-border", "oklch(0.92 0.01 260)"),
        ("--color-card", "oklch(1 0 0)"),
        ("--color-card-foreground", "oklch(0.18 0.02 260)"),
        ("--color-ring", "oklch(0.62 0.18 250)"),
        ("--color-brand", "oklch(0.62 0.18 250)"),
        ("--color-muted", "oklch(0.95 0.01 260)"),
        ("--color-muted-foreground", "oklch(0.55 0.02 260)"),
        ("--color-accent", "oklch(0.94 0.02 250)"),
        ("--color-input", "oklch(0.88 0.01 260)"),
        ("--color-background", "oklch(1 0 0)"),
    ]);
    let settings_card_utilities = [
        "@container",
        "flex",
        "flex-col",
        "gap-4",
        "rounded-xl",
        "border",
        "border-border",
        "bg-card",
        "p-5",
        "text-card-foreground",
        "shadow-sm",
        "hover:border-ring/60",
        "data-[state=open]:border-brand",
        "data-[state=open]:shadow-lg",
        "@md:flex-row",
        "gap-1",
        "text-base",
        "font-semibold",
        "text-sm",
        "text-muted-foreground",
        "grid",
        "gap-x-3",
        "gap-y-2",
        "items-center",
        "gap-3",
        "rounded-md",
        "px-2",
        "py-1.5",
        "hover:bg-accent/50",
        "has-[:checked]:text-brand",
        "group-hover:underline",
        "sr-only",
        "relative",
        "h-5",
        "w-9",
        "rounded-full",
        "bg-input",
        "transition-colors",
        "peer-checked:bg-brand",
        "peer-focus-visible:ring-2",
        "peer-focus-visible:ring-ring",
        "absolute",
        "top-0.5",
        "left-0.5",
        "size-4",
        "bg-background",
        "transition-transform",
        "group-has-[:checked]:translate-x-4",
        "rotate-180",
        "rotate-0",
        "h-1.5",
        "w-full",
        "overflow-hidden",
        "bg-muted",
        "h-full",
        "bg-brand",
        "transition-[width]",
        "w-[13.5rem]",
        "p-3",
        "text-xs",
    ];
    for cls in settings_card_utilities {
        assert!(
            settings_ds.compile_candidate(cls).is_some(),
            "SettingsCard utility `{cls}` failed to compile"
        );
    }
    for hook in ["card", "group", "peer"] {
        assert!(
            settings_ds.compile_candidate(hook).is_none(),
            "non-utility class hook `{hook}` must not compile as a utility"
        );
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
}
