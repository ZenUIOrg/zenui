//! Tailwind 候选下沉后的类冲突检测（保留非交换变体次序并展开简写属性槽位）。
//!
//! 冲突桶以真实下沉后的 `(selector_pattern, sorted_at_rules)` 为键，因此：
//! - 交换变体组合（如 `hover:dark:p-4` 与 `dark:hover:p-6`）归一到同一冲突桶；
//! - 顺序敏感变体组合（如 `*:hover:p-4` 与 `hover:*:p-6`、`before:hover:` 与 `hover:before:`）
//!   落入不同选择器模式，绝不误报；
//! - 同轴简写与长手（如 `p-4` 与 `pt-2`、`px-4` 与 `ps-2`）按原子长手槽位检出真实覆盖，
//!   同时保持方向相关的逻辑/物理对（如 `ps-2` 与 `pl-4`）互不误报，并在双方共同声明同一
//!   简写时折叠回单条简写级告警。

use std::collections::{BTreeMap, BTreeSet};

use crate::lower::ClassConflictWarning;

/// 单条有效下沉规则在冲突分析阶段的规范化快照（基础类选择器已归一为 `&`）。
#[derive(Clone, Debug)]
pub(crate) struct NormalizedConflictRule {
    pub(crate) class_raw: String,
    pub(crate) emission_order: usize,
    pub(crate) selector_pattern: String,
    pub(crate) sorted_at_rules: Vec<(String, String)>,
    pub(crate) decls: Vec<(String, String, bool)>,
    pub(crate) skip_synthetic_tw_content: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ConflictBucket {
    selector_pattern: String,
    sorted_at_rules: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
struct SlotWriter {
    class_raw: String,
    origin_prop: String,
    value: String,
    important: bool,
    emission_order: usize,
}

#[derive(Clone, Debug)]
struct AtomicConflict {
    bucket: ConflictBucket,
    atomic_prop: String,
    winner: String,
    winner_origin_prop: String,
    overridden: String,
    overridden_origin_prop: String,
}

type ClassAtomicSlots = BTreeMap<(ConflictBucket, String), BTreeSet<String>>;

/// 从规范化后的有效下沉规则集合检出确定性的 [`ClassConflictWarning`] 列表。
pub(crate) fn detect_class_conflicts_from_rules(
    rules: &[NormalizedConflictRule],
) -> Vec<ClassConflictWarning> {
    let mut by_slot: BTreeMap<(ConflictBucket, String), Vec<SlotWriter>> = BTreeMap::new();
    let mut class_total_slots: ClassAtomicSlots = BTreeMap::new();

    for rule in rules {
        let bucket = ConflictBucket {
            selector_pattern: rule.selector_pattern.clone(),
            sorted_at_rules: rule.sorted_at_rules.clone(),
        };
        for (prop, val, important) in &rule.decls {
            if prop == "--tw-sort" {
                continue;
            }
            if rule.skip_synthetic_tw_content
                && !*important
                && prop == "content"
                && val == "var(--tw-content)"
            {
                continue;
            }
            for atomic in expand_property_conflict_slots(prop) {
                let atomic_str = atomic.to_owned();
                class_total_slots
                    .entry((bucket.clone(), rule.class_raw.clone()))
                    .or_default()
                    .insert(atomic_str.clone());
                by_slot
                    .entry((bucket.clone(), atomic_str))
                    .or_default()
                    .push(SlotWriter {
                        class_raw: rule.class_raw.clone(),
                        origin_prop: prop.clone(),
                        value: val.clone(),
                        important: *important,
                        emission_order: rule.emission_order,
                    });
            }
        }
    }

    let mut atomic_conflicts: Vec<AtomicConflict> = Vec::new();
    let mut shadowed_slots: ClassAtomicSlots = BTreeMap::new();

    for ((bucket, atomic_prop), writers) in by_slot {
        let mut per_class: Vec<SlotWriter> = Vec::with_capacity(writers.len());
        let mut index_by_class: std::collections::HashMap<String, usize> =
            std::collections::HashMap::with_capacity(writers.len());
        for w in writers {
            if let Some(&idx) = index_by_class.get(&w.class_raw) {
                let existing = &mut per_class[idx];
                if (w.important, w.emission_order) >= (existing.important, existing.emission_order)
                {
                    *existing = w;
                }
            } else {
                let idx = per_class.len();
                index_by_class.insert(w.class_raw.clone(), idx);
                per_class.push(w);
            }
        }
        if per_class.len() < 2 {
            continue;
        }
        per_class.sort_by_key(|e| (e.important, e.emission_order));
        let winner = per_class.last().expect("len >= 2").clone();
        for loser in &per_class[..per_class.len() - 1] {
            if loser.value == winner.value {
                continue;
            }
            shadowed_slots
                .entry((bucket.clone(), loser.class_raw.clone()))
                .or_default()
                .insert(atomic_prop.clone());
            atomic_conflicts.push(AtomicConflict {
                bucket: bucket.clone(),
                atomic_prop: atomic_prop.clone(),
                winner: winner.class_raw.clone(),
                winner_origin_prop: winner.origin_prop.clone(),
                overridden: loser.class_raw.clone(),
                overridden_origin_prop: loser.origin_prop.clone(),
            });
        }
    }

    // 折叠双方共同声明同一简写属性的整组原子冲突（例如 `p-4` vs `p-6` -> 单条 `padding`），
    // 同时保留简写与具体长手间的精准冲突（例如 `p-4` vs `pt-2` -> `padding-top`）。
    let mut grouped: BTreeMap<(ConflictBucket, String, String), Vec<AtomicConflict>> =
        BTreeMap::new();
    for ac in atomic_conflicts {
        grouped
            .entry((ac.bucket.clone(), ac.winner.clone(), ac.overridden.clone()))
            .or_default()
            .push(ac);
    }

    let mut warnings: Vec<ClassConflictWarning> = Vec::new();
    for ((bucket, winner, overridden), group) in grouped {
        let variants = conflict_variant_labels(&winner, &overridden);
        let total = class_total_slots
            .get(&(bucket.clone(), overridden.clone()))
            .map_or(0, BTreeSet::len);
        let shadowed = shadowed_slots
            .get(&(bucket.clone(), overridden.clone()))
            .map_or(0, BTreeSet::len);
        let completely_shadowed = total > 0 && shadowed >= total;

        let mut same_shorthand_slots: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut passthrough: Vec<String> = Vec::new();
        for item in &group {
            if item.winner_origin_prop == item.overridden_origin_prop
                && is_expandable_shorthand(&item.winner_origin_prop)
            {
                same_shorthand_slots
                    .entry(item.winner_origin_prop.clone())
                    .or_default()
                    .insert(item.atomic_prop.clone());
            } else {
                passthrough.push(item.atomic_prop.clone());
            }
        }
        for (sh, covered) in same_shorthand_slots {
            let expected: BTreeSet<String> = expand_property_conflict_slots(&sh)
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
            if covered == expected {
                passthrough.push(sh);
            } else {
                passthrough.extend(covered);
            }
        }
        for property in passthrough {
            warnings.push(ClassConflictWarning {
                property,
                winner: winner.clone(),
                overridden: overridden.clone(),
                variants: variants.clone(),
                completely_shadowed,
            });
        }
    }

    warnings.sort_by(|a, b| {
        (&a.variants, &a.property, &a.overridden, &a.winner).cmp(&(
            &b.variants,
            &b.property,
            &b.overridden,
            &b.winner,
        ))
    });
    warnings.dedup();
    warnings
}

fn conflict_variant_labels(winner: &str, overridden: &str) -> Vec<String> {
    let wv = raw_variant_labels(winner);
    let ov = raw_variant_labels(overridden);
    if wv == ov {
        wv
    } else {
        let mut sorted = wv;
        sorted.sort();
        sorted
    }
}

fn raw_variant_labels(raw: &str) -> Vec<String> {
    let parts = crate::candidate::split_top_level(raw, ':');
    parts[..parts.len().saturating_sub(1)]
        .iter()
        .map(|&s| s.to_owned())
        .collect()
}

fn is_expandable_shorthand(prop: &str) -> bool {
    expand_property_conflict_slots(prop).len() > 1
}

/// 将常见 CSS 简写展开为同轴原子长手冲突槽位，同时保持逻辑与物理属性分槽（`ps-2` 不与 `pl-4` 误报）。
fn expand_property_conflict_slots(prop: &str) -> Vec<&str> {
    match prop {
        "padding" => vec![
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
        "padding-inline" => vec!["padding-inline-start", "padding-inline-end"],
        "padding-block" => vec!["padding-block-start", "padding-block-end"],
        "margin" => vec!["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "margin-inline" => vec!["margin-inline-start", "margin-inline-end"],
        "margin-block" => vec!["margin-block-start", "margin-block-end"],
        "inset" => vec!["top", "right", "bottom", "left"],
        "inset-inline" => vec!["inset-inline-start", "inset-inline-end"],
        "inset-block" => vec!["inset-block-start", "inset-block-end"],
        "scroll-margin" => vec![
            "scroll-margin-top",
            "scroll-margin-right",
            "scroll-margin-bottom",
            "scroll-margin-left",
        ],
        "scroll-margin-inline" => vec!["scroll-margin-inline-start", "scroll-margin-inline-end"],
        "scroll-margin-block" => vec!["scroll-margin-block-start", "scroll-margin-block-end"],
        "scroll-padding" => vec![
            "scroll-padding-top",
            "scroll-padding-right",
            "scroll-padding-bottom",
            "scroll-padding-left",
        ],
        "scroll-padding-inline" => {
            vec!["scroll-padding-inline-start", "scroll-padding-inline-end"]
        }
        "scroll-padding-block" => vec!["scroll-padding-block-start", "scroll-padding-block-end"],
        "gap" => vec!["row-gap", "column-gap"],
        "overflow" => vec!["overflow-x", "overflow-y"],
        "overscroll-behavior" => vec!["overscroll-behavior-x", "overscroll-behavior-y"],
        "place-content" => vec!["align-content", "justify-content"],
        "place-items" => vec!["align-items", "justify-items"],
        "place-self" => vec!["align-self", "justify-self"],
        "flex" => vec!["flex-grow", "flex-shrink", "flex-basis"],
        "grid-column" => vec!["grid-column-start", "grid-column-end"],
        "grid-row" => vec!["grid-row-start", "grid-row-end"],
        "border-radius" => vec![
            "border-top-left-radius",
            "border-top-right-radius",
            "border-bottom-right-radius",
            "border-bottom-left-radius",
        ],
        "border-width" => vec![
            "border-top-width",
            "border-right-width",
            "border-bottom-width",
            "border-left-width",
        ],
        "border-inline-width" => vec!["border-inline-start-width", "border-inline-end-width"],
        "border-block-width" => vec!["border-block-start-width", "border-block-end-width"],
        "border-style" => vec![
            "border-top-style",
            "border-right-style",
            "border-bottom-style",
            "border-left-style",
        ],
        "border-inline-style" => vec!["border-inline-start-style", "border-inline-end-style"],
        "border-block-style" => vec!["border-block-start-style", "border-block-end-style"],
        "border-color" => vec![
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
        ],
        "border-inline-color" => vec!["border-inline-start-color", "border-inline-end-color"],
        "border-block-color" => vec!["border-block-start-color", "border-block-end-color"],
        "border" => vec![
            "border-top-width",
            "border-right-width",
            "border-bottom-width",
            "border-left-width",
            "border-top-style",
            "border-right-style",
            "border-bottom-style",
            "border-left-style",
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
        ],
        "border-top" => vec!["border-top-width", "border-top-style", "border-top-color"],
        "border-right" => vec![
            "border-right-width",
            "border-right-style",
            "border-right-color",
        ],
        "border-bottom" => vec![
            "border-bottom-width",
            "border-bottom-style",
            "border-bottom-color",
        ],
        "border-left" => vec![
            "border-left-width",
            "border-left-style",
            "border-left-color",
        ],
        "outline" => vec!["outline-width", "outline-style", "outline-color"],
        "background" => vec![
            "background-color",
            "background-image",
            "background-position-x",
            "background-position-y",
            "background-size",
            "background-repeat",
            "background-origin",
            "background-clip",
            "background-attachment",
        ],
        "background-position" => vec!["background-position-x", "background-position-y"],
        "text-decoration" => vec![
            "text-decoration-line",
            "text-decoration-style",
            "text-decoration-color",
            "text-decoration-thickness",
        ],
        "text-wrap" => vec!["text-wrap-mode", "text-wrap-style"],
        "white-space" => vec!["white-space-collapse", "text-wrap-mode"],
        "flex-flow" => vec!["flex-direction", "flex-wrap"],
        "grid-area" => vec![
            "grid-row-start",
            "grid-column-start",
            "grid-row-end",
            "grid-column-end",
        ],
        "font" => vec![
            "font-style",
            "font-variant-numeric",
            "font-weight",
            "font-stretch",
            "font-size",
            "line-height",
            "font-family",
            "font-feature-settings",
            "font-variation-settings",
        ],
        "animation" => vec![
            "animation-name",
            "animation-duration",
            "animation-timing-function",
            "animation-delay",
            "animation-iteration-count",
            "animation-direction",
            "animation-fill-mode",
            "animation-play-state",
            "animation-timeline",
            "animation-range-start",
            "animation-range-end",
        ],
        "transition" => vec![
            "transition-property",
            "transition-duration",
            "transition-timing-function",
            "transition-delay",
            "transition-behavior",
        ],
        "columns" => vec![
            "column-width",
            "column-count",
            "column-height",
            "column-wrap",
        ],
        "container" => vec!["container-name", "container-type"],
        "list-style" => vec!["list-style-type", "list-style-position", "list-style-image"],
        "border-inline" => vec![
            "border-inline-start-width",
            "border-inline-end-width",
            "border-inline-start-style",
            "border-inline-end-style",
            "border-inline-start-color",
            "border-inline-end-color",
        ],
        "border-block" => vec![
            "border-block-start-width",
            "border-block-end-width",
            "border-block-start-style",
            "border-block-end-style",
            "border-block-start-color",
            "border-block-end-color",
        ],
        "border-inline-start" => vec![
            "border-inline-start-width",
            "border-inline-start-style",
            "border-inline-start-color",
        ],
        "border-inline-end" => vec![
            "border-inline-end-width",
            "border-inline-end-style",
            "border-inline-end-color",
        ],
        "border-block-start" => vec![
            "border-block-start-width",
            "border-block-start-style",
            "border-block-start-color",
        ],
        "border-block-end" => vec![
            "border-block-end-width",
            "border-block-end-style",
            "border-block-end-color",
        ],
        other => vec![other],
    }
}
