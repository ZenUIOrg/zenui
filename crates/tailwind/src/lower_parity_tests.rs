//! 单一真值源下沉校验与批处理预算一致性回归测试。
//!
//! 覆盖跨全部 Tailwind 入口的匿名/命名嵌套 `@layer`、排序后条件 `@layer`、`@property` 有效性/去重、
//! 保留字面 `&` 选择器去糖节点上限、多候选错误零全局驻留泄漏与超预算 AST 优先级。

use zenui_style::cascade::{CapabilityMatrix, CapabilityStatus, CustomPropId};

use crate::order::AstNode;
use crate::utility::DesignSystem;

#[test]
fn nested_named_layer_under_anonymous_layer_matches_across_all_batch_entry_points() {
    // 1. Pure Tailwind arbitrary variants: `[@layer]:[@layer_child]:z-[i]` (2 layer decls per rule).
    let mut ds = DesignSystem::new();
    let names: Vec<String> = (0..32_769)
        .map(|i| format!("[@layer]:[@layer_child]:z-[{i}]"))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();

    assert!(
        ds.compile_candidates_checked(&refs[..32_768], CapabilityMatrix::FULL_CASCADE)
            .is_ok(),
        "32,768 nested anonymous+named layer rules fit within 65,536 layer declarations"
    );
    assert!(
        ds.lower_candidates_checked(&refs[..32_768], CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert!(ds.lower_candidates(&refs[..32_768]).is_ok());

    assert!(
        ds.compile_candidates_checked(&refs, CapabilityMatrix::FULL_CASCADE)
            .is_err(),
        "32,769 nested anonymous+named layer rules (65,538 layer decls) must fail compile_candidates_checked"
    );
    assert!(
        ds.lower_candidates_checked(&refs, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(ds.lower_candidates(&refs).is_err());

    // 2. Named -> anonymous -> named custom utility (`a.(anonymous).b` = 3 layers; 1 + 2*N unique).
    //    Pack 256 chains per utility (within `MAX_LOWERED_BRANCHES_PER_CANDIDATE = 256` and 4,096 AST nodes).
    let mut ds2 = DesignSystem::new();
    let chain = || {
        AstNode::at_rule(
            "@layer",
            "a",
            vec![AstNode::at_rule(
                "@layer",
                "",
                vec![AstNode::at_rule(
                    "@layer",
                    "b",
                    vec![AstNode::decl("color", "red")],
                )],
            )],
        )
    };
    let mut deep_names = Vec::with_capacity(129);
    for u in 0..129 {
        let count = match u {
            0..=126 => 256,
            127 => 255,
            _ => 1,
        };
        let name = format!("nab-{u}");
        ds2.register_static_utility(name.clone(), (0..count).map(|_| chain()).collect());
        deep_names.push(name);
    }
    let deep_refs: Vec<&str> = deep_names.iter().map(String::as_str).collect();
    // 127*256 + 255 = 32,767 chains => 1 (`a`) + 2 * 32,767 = 65,535 <= 65,536;
    // +1 chain (32,768) => 1 + 2 * 32,768 = 65,537 > 65,536.
    assert!(
        ds2.compile_candidates_checked(&deep_refs[..128], CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert!(
        ds2.compile_candidates_checked(&deep_refs, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(
        ds2.lower_candidates_checked(&deep_refs, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(ds2.lower_candidates(&deep_refs).is_err());
}

#[test]
fn conditional_layer_budget_follows_canonical_sort_order_and_is_permutation_invariant() {
    let make_cond_nodes = || -> Vec<AstNode> {
        (0..256)
            .map(|_| {
                AstNode::at_rule(
                    "@media",
                    "(width >= 1px)",
                    vec![AstNode::at_rule("@layer", "foo", vec![])],
                )
            })
            .collect()
    };

    // Case A: Unconditional `@layer foo` sorts LATE (`zz-uncond`) after 65,536 conditional `aa-cond-*`.
    // Regardless of input order, canonical sorted order visits 65,536 conditionals before `zz-uncond` -> all fail.
    let mut ds_late = DesignSystem::new();
    ds_late.register_static_utility("zz-uncond", vec![AstNode::at_rule("@layer", "foo", vec![])]);
    let cond_early: Vec<String> = (0..256)
        .map(|i| {
            let name = format!("aa-cond-{i}");
            ds_late.register_static_utility(name.clone(), make_cond_nodes());
            name
        })
        .collect();
    let mut uncond_first = vec!["zz-uncond"];
    uncond_first.extend(cond_early.iter().map(String::as_str));
    let mut cond_first: Vec<&str> = cond_early.iter().map(String::as_str).collect();
    cond_first.push("zz-uncond");

    for perm in [&uncond_first, &cond_first] {
        assert!(
            ds_late
                .compile_candidates_checked(perm, CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "compile_candidates_checked must reject when unconditional layer sorts after 65,536 conditionals"
        );
        assert!(
            ds_late
                .lower_candidates_checked(perm, CapabilityMatrix::FULL_CASCADE)
                .is_err()
        );
        assert!(ds_late.lower_candidates(perm).is_err());
    }

    // Case B: Unconditional `@layer foo` sorts EARLY (`aa-uncond`) before 65,536 conditional `zz-cond-*`.
    // Regardless of input order, canonical sorted order visits `aa-uncond` first -> all pass.
    let mut ds_early = DesignSystem::new();
    ds_early.register_static_utility("aa-uncond", vec![AstNode::at_rule("@layer", "foo", vec![])]);
    let cond_late: Vec<String> = (0..256)
        .map(|i| {
            let name = format!("zz-cond-{i}");
            ds_early.register_static_utility(name.clone(), make_cond_nodes());
            name
        })
        .collect();
    let mut late_cond_first: Vec<&str> = cond_late.iter().map(String::as_str).collect();
    late_cond_first.push("aa-uncond");
    let mut early_uncond_first = vec!["aa-uncond"];
    early_uncond_first.extend(cond_late.iter().map(String::as_str));

    for perm in [&late_cond_first, &early_uncond_first] {
        assert!(
            ds_early
                .compile_candidates_checked(perm, CapabilityMatrix::FULL_CASCADE)
                .is_ok(),
            "compile_candidates_checked must accept when unconditional layer sorts before 65,536 conditionals"
        );
        assert!(
            ds_early
                .lower_candidates_checked(perm, CapabilityMatrix::FULL_CASCADE)
                .is_ok()
        );
        assert!(ds_early.lower_candidates(perm).is_ok());
    }

    // Case C: Pure Tailwind arbitrary variants in both permutations (unconditional sorts before `@media`).
    let mut ds_tw = DesignSystem::new();
    let tw_cond: Vec<String> = (0..65_536)
        .map(|i| format!("[@media_screen]:[@layer_shared]:[unknown-{i}:1px]"))
        .collect();
    let tw_uncond = "[@layer_shared]:[unknown-u:1px]";
    let mut tw_cond_first: Vec<&str> = tw_cond.iter().map(String::as_str).collect();
    tw_cond_first.push(tw_uncond);
    let mut tw_uncond_first = vec![tw_uncond];
    tw_uncond_first.extend(tw_cond.iter().map(String::as_str));

    for perm in [&tw_cond_first, &tw_uncond_first] {
        assert!(
            ds_tw
                .compile_candidates_checked(perm, CapabilityMatrix::FULL_CASCADE)
                .is_ok()
        );
        assert!(
            ds_tw
                .lower_candidates_checked(perm, CapabilityMatrix::FULL_CASCADE)
                .is_ok()
        );
    }
    assert!(ds_tw.lower_candidates(&tw_cond_first).is_ok());
}

#[test]
fn full_cascade_property_batch_budget_matches_semantic_validation_and_deduplication() {
    // 1. 65,537 semantically invalid `@property` registrations consume 0 slots across all 3 batch APIs.
    //    Each utility holds at most 1,000 `@property` blocks inside `AtRoot` (`1 + 4,000 <= 4,096` nodes).
    let mut ds_invalid = DesignSystem::new();
    let mut invalid_names = Vec::new();
    let mut id = 0usize;
    for u in 0..66 {
        let count = if u < 65 { 1_000 } else { 537 };
        let props: Vec<AstNode> = (0..count)
            .map(|_| {
                let (syntax, init) = match id % 3 {
                    0 => ("\"<length>\"", "red"),
                    1 => ("\"<length>\"", "1rem"),
                    _ => ("\"*\"", "var(--a)"),
                };
                let node = AstNode::at_rule(
                    "@property",
                    format!("--inv-p{id}"),
                    vec![
                        AstNode::decl("syntax", syntax),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", init),
                    ],
                );
                id += 1;
                node
            })
            .collect();
        let name = format!("inv-u{u}");
        ds_invalid.register_static_utility(name.clone(), vec![AstNode::at_root(props)]);
        invalid_names.push(name);
    }
    let invalid_refs: Vec<&str> = invalid_names.iter().map(String::as_str).collect();
    assert!(
        ds_invalid
            .compile_candidates_checked(&invalid_refs, CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert_eq!(
        ds_invalid
            .lower_candidates_checked(&invalid_refs, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .sheet
            .property_count(),
        0
    );
    assert_eq!(
        ds_invalid
            .lower_candidates(&invalid_refs)
            .unwrap()
            .sheet
            .property_count(),
        0
    );

    // 2. 65,537 duplicate valid `@property --same` reuse a single slot across all 3 batch APIs.
    let mut ds_dup = DesignSystem::new();
    let mut dup_names = Vec::new();
    for u in 0..66 {
        let count = if u < 65 { 1_000 } else { 537 };
        let props: Vec<AstNode> = (0..count)
            .map(|_| {
                AstNode::at_rule(
                    "@property",
                    "--tw-parity-dup-same",
                    vec![
                        AstNode::decl("syntax", "\"<length>\""),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", "0px"),
                    ],
                )
            })
            .collect();
        let name = format!("dup-u{u}");
        ds_dup.register_static_utility(name.clone(), vec![AstNode::at_root(props)]);
        dup_names.push(name);
    }
    let dup_refs: Vec<&str> = dup_names.iter().map(String::as_str).collect();
    assert!(
        ds_dup
            .compile_candidates_checked(&dup_refs, CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert_eq!(
        ds_dup
            .lower_candidates_checked(&dup_refs, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .sheet
            .property_count(),
        1
    );
    assert_eq!(
        ds_dup
            .lower_candidates(&dup_refs)
            .unwrap()
            .sheet
            .property_count(),
        1
    );

    // 3. 65,536 distinct valid `@property` pass `compile_candidates_checked`, while 65,537 fail all 3.
    let mut ds_valid = DesignSystem::new();
    let mut valid_names = Vec::new();
    let mut vid = 0usize;
    for u in 0..67 {
        let count = match u {
            0..=64 => 1_000,
            65 => 536,
            _ => 1,
        };
        let props: Vec<AstNode> = (0..count)
            .map(|_| {
                let node = AstNode::at_rule(
                    "@property",
                    format!("--tw-parity-valid-{vid}"),
                    vec![
                        AstNode::decl("syntax", "\"<length>\""),
                        AstNode::decl("inherits", "false"),
                        AstNode::decl("initial-value", "0px"),
                    ],
                );
                vid += 1;
                node
            })
            .collect();
        let name = format!("val-u{u}");
        ds_valid.register_static_utility(name.clone(), vec![AstNode::at_root(props)]);
        valid_names.push(name);
    }
    let valid_refs: Vec<&str> = valid_names.iter().map(String::as_str).collect();
    assert!(
        ds_valid
            .compile_candidates_checked(&valid_refs[..66], CapabilityMatrix::FULL_CASCADE)
            .is_ok()
    );
    assert!(
        ds_valid
            .compile_candidates_checked(&valid_refs, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(
        ds_valid
            .lower_candidates_checked(&valid_refs, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(ds_valid.lower_candidates(&valid_refs).is_err());
}

#[test]
fn unreplaced_ampersand_desugar_node_budget_enforced_across_all_five_entry_points() {
    let mut ds = DesignSystem::new();
    let comma_amps = vec!["&"; 700].join(",");
    let repeat_amps = "&".repeat(1_200);
    for cand in [
        format!("[:IS({comma_amps})]:flex"),
        format!("[:WHERE({comma_amps})]:flex"),
        format!("[:NOT({comma_amps})]:flex"),
        format!("[:HAS({comma_amps})]:flex"),
        format!("[:host({repeat_amps})]:flex"),
        format!("[:host-context({repeat_amps})]:flex"),
        format!("[::slotted({repeat_amps})]:flex"),
    ] {
        let compiled = ds
            .compile_candidate(&cand)
            .unwrap_or_else(|| panic!("`{cand}` should compile"));
        assert!(
            compiled
                .check_capability(CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "check_capability must enforce desugar node budget on `{cand}`"
        );
        assert!(
            ds.compile_checked(&cand, CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "compile_checked must enforce desugar node budget on `{cand}`"
        );
        assert!(
            ds.compile_candidates_checked(&[cand.as_str()], CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "compile_candidates_checked must enforce desugar node budget on `{cand}`"
        );
        assert!(
            ds.lower_candidates_checked(&[cand.as_str()], CapabilityMatrix::FULL_CASCADE)
                .is_err(),
            "lower_candidates_checked must enforce desugar node budget on `{cand}`"
        );
        assert!(
            ds.lower_candidates(&[cand.as_str()]).is_err(),
            "lower_candidates must enforce desugar node budget on `{cand}`"
        );
    }
}

#[test]
fn multi_candidate_errors_do_not_leak_global_interners_and_preserve_over_budget_precedence() {
    let mut ds = DesignSystem::new();
    let bad_desugar = format!("[:IS({})]:flex", vec!["&"; 700].join(","));
    let over_media = format!("{}flex", "sm:".repeat(33));

    // Register a custom utility with hoisted valid `@property` to test property-name leak purity too.
    let prop_leak_fc = "--tw-multicand-err-fc-hoisted";
    let decl_leak_fc = "--tw-multicand-err-fc-decl";
    let decl_leak_cur = "--tw-multicand-err-cur-decl";
    let decl_ok_ctrl = "--tw-multicand-ok-ctrl-decl";

    assert!(CustomPropId::lookup_existing(prop_leak_fc).is_none());
    assert!(CustomPropId::lookup_existing(decl_leak_fc).is_none());
    assert!(CustomPropId::lookup_existing(decl_leak_cur).is_none());

    ds.register_static_utility(
        "u-hoist-fc",
        vec![
            AstNode::at_root(vec![AstNode::at_rule(
                "@property",
                prop_leak_fc,
                vec![
                    AstNode::decl("syntax", "\"<length>\""),
                    AstNode::decl("inherits", "false"),
                    AstNode::decl("initial-value", "0px"),
                ],
            )]),
            AstNode::decl(decl_leak_fc, "1px"),
        ],
    );

    // FULL_CASCADE: first emission valid + hoisted @property, later emission fails desugar node budget.
    let fc_batch = ["u-hoist-fc", bad_desugar.as_str()];
    assert!(
        ds.compile_candidates_checked(&fc_batch, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(
        ds.lower_candidates_checked(&fc_batch, CapabilityMatrix::FULL_CASCADE)
            .is_err()
    );
    assert!(ds.lower_candidates(&fc_batch).is_err());
    assert!(
        CustomPropId::lookup_existing(prop_leak_fc).is_none(),
        "aborted FULL_CASCADE batch must not leak hoisted @property name into PROP_INTERNER"
    );
    assert!(
        CustomPropId::lookup_existing(decl_leak_fc).is_none(),
        "aborted FULL_CASCADE batch must not leak custom property into PROP_INTERNER"
    );

    // CURRENT: first emission valid custom prop, later emission fails MAX_BLOCK_DEPTH (`sm:`×33).
    let cur_valid = format!("[{decl_leak_cur}:1px]");
    let cur_batch = [cur_valid.as_str(), over_media.as_str()];
    assert!(
        ds.compile_candidates_checked(&cur_batch, CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert!(
        ds.lower_candidates_checked(&cur_batch, CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert!(
        CustomPropId::lookup_existing(decl_leak_cur).is_none(),
        "aborted CURRENT batch must not leak custom property into PROP_INTERNER"
    );

    // Positive control: a succeeding batch DOES intern its custom property.
    let ok_cand = format!("[{decl_ok_ctrl}:1px]");
    let lowered = ds
        .lower_candidates_checked(&[ok_cand.as_str()], CapabilityMatrix::CURRENT)
        .expect("positive control lowers cleanly");
    assert_eq!(lowered.sheet.rule_count(), 1);
    assert!(CustomPropId::lookup_existing(decl_ok_ctrl).is_some());

    // Over-budget custom utility AST takes pre-pass precedence in both `compile_candidates_checked`
    // and `lower_candidates_checked` even when preceded by a capability-rejected candidate.
    let mut deep_ast = vec![AstNode::decl("color", "red")];
    for _ in 0..70 {
        deep_ast = vec![AstNode::rule("& > .x", deep_ast)];
    }
    ds.register_static_utility("u-over-budget-ast", deep_ast);
    let prec_batch = ["inline-flex", "u-over-budget-ast"];
    let compile_err = ds
        .compile_candidates_checked(&prec_batch, CapabilityMatrix::CURRENT)
        .expect_err("compile_candidates_checked must fail on over-budget AST pre-pass");
    assert_eq!(compile_err.target, "u-over-budget-ast");
    assert!(matches!(
        compile_err.status,
        CapabilityStatus::Unsupported { .. }
    ));
    let lower_err = ds
        .lower_candidates_checked(&prec_batch, CapabilityMatrix::CURRENT)
        .expect_err("lower_candidates_checked must fail on over-budget AST pre-pass");
    assert!(matches!(lower_err, crate::lower::LowerError::Parse(_)));
}
