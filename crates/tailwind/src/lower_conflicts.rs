//! Tailwind 候选下沉后的类冲突检测（保留非交换变体次序并展开简写属性槽位）。
//!
//! 冲突桶以真实下沉后的 `(selector_pattern, sorted_at_rules)` 为键，因此：
//! - 交换变体组合（如 `hover:dark:p-4` 与 `dark:hover:p-6`）归一到同一冲突桶；
//! - 顺序敏感变体组合（如 `*:hover:p-4` 与 `hover:*:p-6`、`before:hover:` 与 `hover:before:`）
//!   落入不同选择器模式，绝不误报；
//! - 同轴简写与长手（如 `p-4` 与 `pt-2`、`px-4` 与 `ps-2`）按原子长手槽位检出真实覆盖，
//!   同时保持方向相关的逻辑/物理对（如 `ps-2` 与 `pl-4`）互不误报，并在双方共同声明同一
//!   简写时折叠回单条简写级告警。

use std::collections::{HashMap, HashSet};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct BucketId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ClassId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PropId(u32);

type BucketKey<'a> = (&'a str, &'a [(String, String)]);

#[derive(Clone, Copy, Debug)]
struct SlotWriter<'a> {
    class_id: ClassId,
    origin_prop: PropId,
    value: &'a str,
    important: bool,
    emission_order: usize,
}

#[derive(Clone, Copy, Debug)]
struct AtomicConflict {
    bucket_id: BucketId,
    atomic_prop: PropId,
    winner: ClassId,
    winner_origin_prop: PropId,
    overridden: ClassId,
    overridden_origin_prop: PropId,
}

/// 从规范化后的有效下沉规则集合检出确定性的 [`ClassConflictWarning`] 列表。
///
/// 通过将冲突桶、源类名与属性名借用驻留为紧凑整数句柄，避免同一槽位下大量竞争类
/// 重复克隆长选择器模式与重复切分变体前缀，使单槽位分析保持线性复杂度。
pub(crate) fn detect_class_conflicts_from_rules(
    rules: &[NormalizedConflictRule],
) -> Vec<ClassConflictWarning> {
    let mut bucket_ids: HashMap<BucketKey<'_>, BucketId> = HashMap::new();
    let mut class_ids: HashMap<&str, ClassId> = HashMap::new();
    let mut classes: Vec<&str> = Vec::new();
    let mut prop_ids: HashMap<&str, PropId> = HashMap::new();
    let mut props: Vec<&str> = Vec::new();

    let mut by_slot: HashMap<(BucketId, PropId), Vec<SlotWriter<'_>>> = HashMap::new();
    let mut class_total_slots: HashMap<(BucketId, ClassId), HashSet<PropId>> = HashMap::new();

    for rule in rules {
        let bucket_key = (
            rule.selector_pattern.as_str(),
            rule.sorted_at_rules.as_slice(),
        );
        let next_bucket = bucket_ids.len() as u32;
        let bucket_id = *bucket_ids
            .entry(bucket_key)
            .or_insert(BucketId(next_bucket));
        let class_id = if let Some(&id) = class_ids.get(rule.class_raw.as_str()) {
            id
        } else {
            let id = ClassId(classes.len() as u32);
            classes.push(rule.class_raw.as_str());
            class_ids.insert(rule.class_raw.as_str(), id);
            id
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
            let origin_prop = if let Some(&id) = prop_ids.get(prop.as_str()) {
                id
            } else {
                let id = PropId(props.len() as u32);
                props.push(prop.as_str());
                prop_ids.insert(prop.as_str(), id);
                id
            };
            let single = [prop.as_str()];
            let slots: &[&str] = expand_shorthand_conflict_slots(prop).unwrap_or(&single);
            let total_set = class_total_slots.entry((bucket_id, class_id)).or_default();
            for &atomic in slots {
                let atomic_prop = if atomic == prop.as_str() {
                    origin_prop
                } else if let Some(&id) = prop_ids.get(atomic) {
                    id
                } else {
                    let id = PropId(props.len() as u32);
                    props.push(atomic);
                    prop_ids.insert(atomic, id);
                    id
                };
                total_set.insert(atomic_prop);
                by_slot
                    .entry((bucket_id, atomic_prop))
                    .or_default()
                    .push(SlotWriter {
                        class_id,
                        origin_prop,
                        value: val.as_str(),
                        important: *important,
                        emission_order: rule.emission_order,
                    });
            }
        }
    }

    let mut atomic_conflicts: Vec<AtomicConflict> = Vec::new();
    let mut shadowed_slots: HashMap<(BucketId, ClassId), HashSet<PropId>> = HashMap::new();

    for ((bucket_id, atomic_prop), writers) in by_slot {
        let mut per_class: Vec<SlotWriter<'_>> = Vec::with_capacity(writers.len());
        let mut index_by_class: HashMap<ClassId, usize> = HashMap::with_capacity(writers.len());
        for w in writers {
            if let Some(&idx) = index_by_class.get(&w.class_id) {
                let existing = &mut per_class[idx];
                if (w.important, w.emission_order) >= (existing.important, existing.emission_order)
                {
                    *existing = w;
                }
            } else {
                let idx = per_class.len();
                index_by_class.insert(w.class_id, idx);
                per_class.push(w);
            }
        }
        if per_class.len() < 2 {
            continue;
        }
        let winner = per_class
            .iter()
            .copied()
            .max_by_key(|e| (e.important, e.emission_order))
            .expect("len >= 2");
        for loser in per_class {
            if loser.class_id == winner.class_id || loser.value == winner.value {
                continue;
            }
            shadowed_slots
                .entry((bucket_id, loser.class_id))
                .or_default()
                .insert(atomic_prop);
            atomic_conflicts.push(AtomicConflict {
                bucket_id,
                atomic_prop,
                winner: winner.class_id,
                winner_origin_prop: winner.origin_prop,
                overridden: loser.class_id,
                overridden_origin_prop: loser.origin_prop,
            });
        }
    }

    // 折叠双方共同声明同一简写属性的整组原子冲突（例如 `p-4` vs `p-6` -> 单条 `padding`），
    // 同时保留简写与具体长手间的精准冲突（例如 `p-4` vs `pt-2` -> `padding-top`）。
    let mut grouped: HashMap<(BucketId, ClassId, ClassId), Vec<AtomicConflict>> =
        HashMap::with_capacity(atomic_conflicts.len());
    for ac in atomic_conflicts {
        grouped
            .entry((ac.bucket_id, ac.winner, ac.overridden))
            .or_default()
            .push(ac);
    }

    let mut raw_variants_cache: Vec<Option<Vec<String>>> = vec![None; classes.len()];
    let mut sorted_variants_cache: Vec<Option<Vec<String>>> = vec![None; classes.len()];
    let mut warnings: Vec<ClassConflictWarning> = Vec::with_capacity(grouped.len());

    for ((bucket_id, winner_id, overridden_id), group) in grouped {
        let w_idx = winner_id.0 as usize;
        let o_idx = overridden_id.0 as usize;
        if raw_variants_cache[w_idx].is_none() {
            raw_variants_cache[w_idx] = Some(raw_variant_labels(classes[w_idx]));
        }
        if raw_variants_cache[o_idx].is_none() {
            raw_variants_cache[o_idx] = Some(raw_variant_labels(classes[o_idx]));
        }
        let variants = {
            let wv = raw_variants_cache[w_idx].as_deref().unwrap_or(&[]);
            let ov = raw_variants_cache[o_idx].as_deref().unwrap_or(&[]);
            if wv == ov {
                wv.to_vec()
            } else {
                sorted_variants_cache[w_idx]
                    .get_or_insert_with(|| {
                        let mut s = wv.to_vec();
                        s.sort();
                        s
                    })
                    .clone()
            }
        };

        let total = class_total_slots
            .get(&(bucket_id, overridden_id))
            .map_or(0, HashSet::len);
        let shadowed = shadowed_slots
            .get(&(bucket_id, overridden_id))
            .map_or(0, HashSet::len);
        let completely_shadowed = total > 0 && shadowed >= total;

        let winner_str = classes[w_idx];
        let overridden_str = classes[o_idx];

        // 单槽位非简写快速路径：避免为常见原子/自定义属性冲突分配临时哈希表。
        if let [only] = group.as_slice()
            && (only.winner_origin_prop != only.overridden_origin_prop
                || expand_shorthand_conflict_slots(props[only.winner_origin_prop.0 as usize])
                    .is_none())
        {
            warnings.push(ClassConflictWarning {
                property: props[only.atomic_prop.0 as usize].to_owned(),
                winner: winner_str.to_owned(),
                overridden: overridden_str.to_owned(),
                variants,
                completely_shadowed,
            });
            continue;
        }

        let mut same_shorthand_slots: HashMap<PropId, HashSet<PropId>> = HashMap::new();
        let mut passthrough: Vec<&str> = Vec::with_capacity(group.len());
        for item in &group {
            if item.winner_origin_prop == item.overridden_origin_prop
                && expand_shorthand_conflict_slots(props[item.winner_origin_prop.0 as usize])
                    .is_some()
            {
                same_shorthand_slots
                    .entry(item.winner_origin_prop)
                    .or_default()
                    .insert(item.atomic_prop);
            } else {
                passthrough.push(props[item.atomic_prop.0 as usize]);
            }
        }
        for (sh_id, covered) in same_shorthand_slots {
            let sh = props[sh_id.0 as usize];
            let expected = expand_shorthand_conflict_slots(sh).unwrap_or(&[]);
            if covered.len() == expected.len()
                && expected
                    .iter()
                    .all(|&name| prop_ids.get(name).is_some_and(|id| covered.contains(id)))
            {
                passthrough.push(sh);
            } else {
                passthrough.extend(covered.into_iter().map(|id| props[id.0 as usize]));
            }
        }
        for property in passthrough {
            warnings.push(ClassConflictWarning {
                property: property.to_owned(),
                winner: winner_str.to_owned(),
                overridden: overridden_str.to_owned(),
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

fn raw_variant_labels(raw: &str) -> Vec<String> {
    let parts = crate::candidate::split_top_level(raw, ':');
    parts[..parts.len().saturating_sub(1)]
        .iter()
        .map(|&s| s.to_owned())
        .collect()
}

/// 将常见 CSS 简写展开为同轴原子长手冲突槽位，同时保持逻辑与物理属性分槽（`ps-2` 不与 `pl-4` 误报）。
/// 非简写原子属性与自定义属性返回 `None`（调用方直接复用自身属性名作为单槽位）。
fn expand_shorthand_conflict_slots(prop: &str) -> Option<&'static [&'static str]> {
    Some(match prop {
        "padding" => &[
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
        "padding-inline" => &["padding-inline-start", "padding-inline-end"],
        "padding-block" => &["padding-block-start", "padding-block-end"],
        "margin" => &["margin-top", "margin-right", "margin-bottom", "margin-left"],
        "margin-inline" => &["margin-inline-start", "margin-inline-end"],
        "margin-block" => &["margin-block-start", "margin-block-end"],
        "inset" => &["top", "right", "bottom", "left"],
        "inset-inline" => &["inset-inline-start", "inset-inline-end"],
        "inset-block" => &["inset-block-start", "inset-block-end"],
        "scroll-margin" => &[
            "scroll-margin-top",
            "scroll-margin-right",
            "scroll-margin-bottom",
            "scroll-margin-left",
        ],
        "scroll-margin-inline" => &["scroll-margin-inline-start", "scroll-margin-inline-end"],
        "scroll-margin-block" => &["scroll-margin-block-start", "scroll-margin-block-end"],
        "scroll-padding" => &[
            "scroll-padding-top",
            "scroll-padding-right",
            "scroll-padding-bottom",
            "scroll-padding-left",
        ],
        "scroll-padding-inline" => &["scroll-padding-inline-start", "scroll-padding-inline-end"],
        "scroll-padding-block" => &["scroll-padding-block-start", "scroll-padding-block-end"],
        "gap" => &["row-gap", "column-gap"],
        "overflow" => &["overflow-x", "overflow-y"],
        "overscroll-behavior" => &["overscroll-behavior-x", "overscroll-behavior-y"],
        "place-content" => &["align-content", "justify-content"],
        "place-items" => &["align-items", "justify-items"],
        "place-self" => &["align-self", "justify-self"],
        "flex" => &["flex-grow", "flex-shrink", "flex-basis"],
        "grid-column" => &["grid-column-start", "grid-column-end"],
        "grid-row" => &["grid-row-start", "grid-row-end"],
        "border-radius" => &[
            "border-top-left-radius",
            "border-top-right-radius",
            "border-bottom-right-radius",
            "border-bottom-left-radius",
        ],
        "border-width" => &[
            "border-top-width",
            "border-right-width",
            "border-bottom-width",
            "border-left-width",
        ],
        "border-inline-width" => &["border-inline-start-width", "border-inline-end-width"],
        "border-block-width" => &["border-block-start-width", "border-block-end-width"],
        "border-style" => &[
            "border-top-style",
            "border-right-style",
            "border-bottom-style",
            "border-left-style",
        ],
        "border-inline-style" => &["border-inline-start-style", "border-inline-end-style"],
        "border-block-style" => &["border-block-start-style", "border-block-end-style"],
        "border-color" => &[
            "border-top-color",
            "border-right-color",
            "border-bottom-color",
            "border-left-color",
        ],
        "border-inline-color" => &["border-inline-start-color", "border-inline-end-color"],
        "border-block-color" => &["border-block-start-color", "border-block-end-color"],
        "border" => &[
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
        "border-top" => &["border-top-width", "border-top-style", "border-top-color"],
        "border-right" => &[
            "border-right-width",
            "border-right-style",
            "border-right-color",
        ],
        "border-bottom" => &[
            "border-bottom-width",
            "border-bottom-style",
            "border-bottom-color",
        ],
        "border-left" => &[
            "border-left-width",
            "border-left-style",
            "border-left-color",
        ],
        "outline" => &["outline-width", "outline-style", "outline-color"],
        "background" => &[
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
        "background-position" => &["background-position-x", "background-position-y"],
        "text-decoration" => &[
            "text-decoration-line",
            "text-decoration-style",
            "text-decoration-color",
            "text-decoration-thickness",
        ],
        "text-wrap" => &["text-wrap-mode", "text-wrap-style"],
        "white-space" => &["white-space-collapse", "text-wrap-mode"],
        "flex-flow" => &["flex-direction", "flex-wrap"],
        "grid-area" => &[
            "grid-row-start",
            "grid-column-start",
            "grid-row-end",
            "grid-column-end",
        ],
        "grid-template" => &[
            "grid-template-rows",
            "grid-template-columns",
            "grid-template-areas",
        ],
        "grid" => &[
            "grid-template-rows",
            "grid-template-columns",
            "grid-template-areas",
            "grid-auto-rows",
            "grid-auto-columns",
            "grid-auto-flow",
        ],
        "animation-range" => &["animation-range-start", "animation-range-end"],
        "-webkit-user-select" => &["user-select"],
        "mask" => &[
            "mask-image",
            "mask-position",
            "mask-size",
            "mask-repeat",
            "mask-origin",
            "mask-clip",
            "mask-composite",
            "mask-mode",
        ],
        "font" => &[
            "font-style",
            "font-variant-caps",
            "font-variant-numeric",
            "font-weight",
            "font-stretch",
            "font-size",
            "line-height",
            "font-family",
            "font-feature-settings",
            "font-variation-settings",
        ],
        "animation" => &[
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
        "transition" => &[
            "transition-property",
            "transition-duration",
            "transition-timing-function",
            "transition-delay",
            "transition-behavior",
        ],
        "columns" => &[
            "column-width",
            "column-count",
            "column-height",
            "column-wrap",
        ],
        "container" => &["container-name", "container-type"],
        "list-style" => &["list-style-type", "list-style-position", "list-style-image"],
        "border-inline" => &[
            "border-inline-start-width",
            "border-inline-end-width",
            "border-inline-start-style",
            "border-inline-end-style",
            "border-inline-start-color",
            "border-inline-end-color",
        ],
        "border-block" => &[
            "border-block-start-width",
            "border-block-end-width",
            "border-block-start-style",
            "border-block-end-style",
            "border-block-start-color",
            "border-block-end-color",
        ],
        "border-inline-start" => &[
            "border-inline-start-width",
            "border-inline-start-style",
            "border-inline-start-color",
        ],
        "border-inline-end" => &[
            "border-inline-end-width",
            "border-inline-end-style",
            "border-inline-end-color",
        ],
        "border-block-start" => &[
            "border-block-start-width",
            "border-block-start-style",
            "border-block-start-color",
        ],
        "border-block-end" => &[
            "border-block-end-width",
            "border-block-end-style",
            "border-block-end-color",
        ],
        _ => return None,
    })
}
