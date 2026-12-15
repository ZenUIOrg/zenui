use std::collections::HashSet;

use zenui_css::parser::{ParsedRule, parse_stylesheet};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::{CapabilityMatrix, CompiledSheet};

use crate::tables::{variant_order, variant_parity_vectors};
use crate::utility::DesignSystem;

#[derive(Debug, PartialEq)]
struct NormalizedRule {
    selector: zenui_css::selector::SelectorList,
    conditions: Vec<zenui_css::parser::RuleCondition>,
    decls: Vec<(String, String, bool)>,
}

fn parse_normalized_rules(css: &str) -> (Vec<NormalizedRule>, usize) {
    let parsed = parse_stylesheet(css, SelectorProfile::FullCascade).expect("parse stylesheet");
    let mut rules = Vec::new();
    let mut prop_count = 0usize;
    for r in parsed.rules {
        match r {
            ParsedRule::Style {
                selector,
                declarations,
                conditions,
                ..
            } => {
                let decls = declarations
                    .into_iter()
                    .map(|d| {
                        (
                            d.property.to_ascii_lowercase(),
                            d.raw_value.trim().to_owned(),
                            d.important,
                        )
                    })
                    .collect();
                let conditions = conditions.iter().map(|c| c.as_ref().clone()).collect();
                rules.push(NormalizedRule {
                    selector,
                    conditions,
                    decls,
                });
            }
            ParsedRule::Property { .. } => prop_count += 1,
            ParsedRule::Keyframes { .. } => {}
        }
    }
    (rules, prop_count)
}

#[test]
fn all_88_registered_and_arbitrary_tailwind_4_3_5_variant_vectors_match_zero_diff() {
    let vectors = variant_parity_vectors::all();
    assert!(
        vectors.len() >= 190,
        "expected comprehensive variant parity matrix, got {}",
        vectors.len()
    );

    // Mechanically verify 100% (88/88) coverage of `variant-order.tsv`.
    let covered: HashSet<&str> = vectors
        .iter()
        .filter(|v| v.registered != "-")
        .map(|v| v.registered)
        .collect();
    for entry in variant_order::variants() {
        assert!(
            covered.contains(entry.name),
            "registered variant `{}` missing from variant-parity-vectors.tsv",
            entry.name
        );
    }

    let mut ds = DesignSystem::new();
    let mut mismatches = Vec::new();

    for vec in vectors {
        let lowered = ds
            .lower_candidates(&[vec.candidate])
            .unwrap_or_else(|e| panic!("lowering `{}` failed: {e}", vec.candidate));
        if !vec.emitted {
            if lowered.sheet.rule_count() != 0 || lowered.sheet.property_count() != 0 {
                mismatches.push(format!(
                    "[{}] `{}`: expected rejected (0 rules / 0 @property), got {} rules / {} @property",
                    vec.category,
                    vec.candidate,
                    lowered.sheet.rule_count(),
                    lowered.sheet.property_count()
                ));
            }
            continue;
        }

        let tw_sheet = CompiledSheet::parse_css(&vec.css, CapabilityMatrix::FULL_CASCADE)
            .unwrap_or_else(|e| panic!("parse tailwind css for `{}` failed: {e}", vec.candidate));
        if lowered.sheet.rule_count() != tw_sheet.rule_count()
            || lowered.sheet.property_count() != tw_sheet.property_count()
        {
            mismatches.push(format!(
                "[{}] `{}`: sheet counts mismatch (zenui {}r/{}p vs tw {}r/{}p)\n  tw css: {}",
                vec.category,
                vec.candidate,
                lowered.sheet.rule_count(),
                lowered.sheet.property_count(),
                tw_sheet.rule_count(),
                tw_sheet.property_count(),
                vec.css.trim()
            ));
            continue;
        }

        let zenui_css = ds
            .lower_candidate_debug_css(vec.candidate)
            .unwrap_or_else(|e| panic!("debug css for `{}` failed: {e}", vec.candidate));
        let (zenui_rules, zenui_props) = parse_normalized_rules(&zenui_css);
        let (tw_rules, tw_props) = parse_normalized_rules(&vec.css);
        if zenui_rules != tw_rules || zenui_props != tw_props {
            mismatches.push(format!(
                "[{}] `{}`: parsed AST mismatch\n  zenui css:\n{}\n  tw css:\n{}",
                vec.category,
                vec.candidate,
                zenui_css.trim(),
                vec.css.trim()
            ));
        }
    }

    assert!(
        mismatches.is_empty(),
        "{} / {} variant parity mismatches:\n\n{}",
        mismatches.len(),
        vectors.len(),
        mismatches.join("\n\n")
    );
}
