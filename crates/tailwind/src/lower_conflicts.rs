//! Tailwind 候选下沉后的类冲突检测（保留非交换变体次序并按 LTR ∩ RTL 双方向展开简写属性槽位）。
//!
//! 冲突桶以真实下沉后的 `(selector_pattern, sorted_at_rules)` 为键，因此：
//! - 交换变体组合（如 `hover:dark:p-4` 与 `dark:hover:p-6`）归一到同一冲突桶；
//! - 顺序敏感变体组合（如 `*:hover:p-4` 与 `hover:*:p-6`、`before:hover:` 与 `hover:before:`）
//!   落入不同选择器模式，绝不误报；
//! - 全边物理简写与逻辑简写/长手（如 `p-4` 与 `px-2`/`py-2`/`ps-2`、`rounded-md` 与 `rounded-s-lg`、
//!   `w-4` 与 `[inline-size:10px]`）通过 LTR ∩ RTL 双书写方向交集检出所有方向无关的真实覆盖，
//!   同时保持方向相关的逻辑/物理对（如 `ps-2` 与 `pl-4`、`rounded-ss-lg` 与 `rounded-tl-sm`）互不误报。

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

#[derive(Clone, Copy)]
struct ConflictSlot {
    /// 水平 LTR 书写模式下的物理原子槽位名。
    ltr: &'static str,
    /// 水平 RTL 书写模式下的物理原子槽位名（非方向敏感槽位等于 `ltr`）。
    rtl: &'static str,
    /// 单槽位报告时优先展示的属性名（如 `padding-inline-start`）。
    label: &'static str,
}

macro_rules! phys {
    ($name:expr $(,)?) => {
        ConflictSlot {
            ltr: $name,
            rtl: $name,
            label: $name,
        }
    };
}

macro_rules! alias {
    ($phys_name:expr, $label:expr $(,)?) => {
        ConflictSlot {
            ltr: $phys_name,
            rtl: $phys_name,
            label: $label,
        }
    };
}

macro_rules! dir_slot {
    ($ltr:expr, $rtl:expr, $label:expr $(,)?) => {
        ConflictSlot {
            ltr: $ltr,
            rtl: $rtl,
            label: $label,
        }
    };
}

#[derive(Clone, Copy, Debug)]
struct SlotWriter<'a> {
    class_id: ClassId,
    origin_prop: PropId,
    rtl_slot: PropId,
    label_prop: PropId,
    value: &'a str,
    important: bool,
    emission_order: usize,
}

#[derive(Clone, Copy, Debug)]
struct AtomicConflict {
    bucket_id: BucketId,
    ltr_prop: PropId,
    display_label: PropId,
    winner: ClassId,
    winner_origin_prop: PropId,
    overridden: ClassId,
    overridden_origin_prop: PropId,
}

fn intern_prop<'a>(
    name: &'a str,
    prop_ids: &mut HashMap<&'a str, PropId>,
    props: &mut Vec<&'a str>,
) -> PropId {
    if let Some(&id) = prop_ids.get(name) {
        id
    } else {
        let id = PropId(props.len() as u32);
        props.push(name);
        prop_ids.insert(name, id);
        id
    }
}

/// 判断物理原子槽位是否属于可能在水平 RTL 模式下被行内逻辑属性重映射的 20 个物理槽位。
///
/// 其余属性（如 `z-index`、`--*`、`color`、`width`、`padding-top`）在 LTR/RTL 下完全同槽，
/// 跳过 RTL 索引建表以保持大规模单槽位回归（10,000 候选）的严格线性零额外开销。
fn is_inline_axis_physical_slot(prop: &str) -> bool {
    matches!(
        prop,
        "padding-left"
            | "padding-right"
            | "margin-left"
            | "margin-right"
            | "left"
            | "right"
            | "scroll-padding-left"
            | "scroll-padding-right"
            | "scroll-margin-left"
            | "scroll-margin-right"
            | "border-left-width"
            | "border-right-width"
            | "border-left-style"
            | "border-right-style"
            | "border-left-color"
            | "border-right-color"
            | "border-top-left-radius"
            | "border-top-right-radius"
            | "border-bottom-left-radius"
            | "border-bottom-right-radius"
    )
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

    let mut by_ltr_slot: HashMap<(BucketId, PropId), Vec<SlotWriter<'_>>> = HashMap::new();
    let mut by_rtl_slot: HashMap<(BucketId, PropId), HashMap<ClassId, SlotWriter<'_>>> =
        HashMap::new();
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
            let origin_prop = intern_prop(prop.as_str(), &mut prop_ids, &mut props);
            let total_set = class_total_slots.entry((bucket_id, class_id)).or_default();
            if let Some(slots) = expand_shorthand_conflict_slots(prop) {
                for slot in slots {
                    let ltr_prop = if slot.ltr == prop.as_str() {
                        origin_prop
                    } else {
                        intern_prop(slot.ltr, &mut prop_ids, &mut props)
                    };
                    let rtl_prop = if slot.rtl == slot.ltr {
                        ltr_prop
                    } else {
                        intern_prop(slot.rtl, &mut prop_ids, &mut props)
                    };
                    let label_prop = if slot.label == slot.ltr {
                        ltr_prop
                    } else if slot.label == prop.as_str() {
                        origin_prop
                    } else {
                        intern_prop(slot.label, &mut prop_ids, &mut props)
                    };
                    let writer = SlotWriter {
                        class_id,
                        origin_prop,
                        rtl_slot: rtl_prop,
                        label_prop,
                        value: val.as_str(),
                        important: *important,
                        emission_order: rule.emission_order,
                    };
                    total_set.insert(ltr_prop);
                    by_ltr_slot
                        .entry((bucket_id, ltr_prop))
                        .or_default()
                        .push(writer);
                    if is_inline_axis_physical_slot(slot.ltr) {
                        let rtl_map = by_rtl_slot.entry((bucket_id, rtl_prop)).or_default();
                        rtl_map
                            .entry(class_id)
                            .and_modify(|existing| {
                                if (writer.important, writer.emission_order)
                                    >= (existing.important, existing.emission_order)
                                {
                                    *existing = writer;
                                }
                            })
                            .or_insert(writer);
                    }
                }
            } else {
                let writer = SlotWriter {
                    class_id,
                    origin_prop,
                    rtl_slot: origin_prop,
                    label_prop: origin_prop,
                    value: val.as_str(),
                    important: *important,
                    emission_order: rule.emission_order,
                };
                total_set.insert(origin_prop);
                by_ltr_slot
                    .entry((bucket_id, origin_prop))
                    .or_default()
                    .push(writer);
                if is_inline_axis_physical_slot(prop) {
                    let rtl_map = by_rtl_slot.entry((bucket_id, origin_prop)).or_default();
                    rtl_map
                        .entry(class_id)
                        .and_modify(|existing| {
                            if (writer.important, writer.emission_order)
                                >= (existing.important, existing.emission_order)
                            {
                                *existing = writer;
                            }
                        })
                        .or_insert(writer);
                }
            }
        }
    }

    let rtl_collides =
        |bucket_id: BucketId, rtl_prop: PropId, winner: ClassId, loser: ClassId| -> bool {
            let Some(map) = by_rtl_slot.get(&(bucket_id, rtl_prop)) else {
                return false;
            };
            let (Some(w_rtl), Some(l_rtl)) = (map.get(&winner), map.get(&loser)) else {
                return false;
            };
            w_rtl.value != l_rtl.value
                && (w_rtl.important, w_rtl.emission_order)
                    >= (l_rtl.important, l_rtl.emission_order)
        };

    let mut atomic_conflicts: Vec<AtomicConflict> = Vec::new();
    let mut shadowed_slots: HashMap<(BucketId, ClassId), HashSet<PropId>> = HashMap::new();

    for ((bucket_id, ltr_prop), writers) in by_ltr_slot {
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
            let display_label = if winner.rtl_slot == ltr_prop && loser.rtl_slot == ltr_prop {
                ltr_prop
            } else if winner.rtl_slot != ltr_prop
                && rtl_collides(bucket_id, winner.rtl_slot, winner.class_id, loser.class_id)
            {
                winner.label_prop
            } else if loser.rtl_slot != ltr_prop
                && rtl_collides(bucket_id, loser.rtl_slot, winner.class_id, loser.class_id)
            {
                loser.label_prop
            } else if rtl_collides(bucket_id, ltr_prop, winner.class_id, loser.class_id) {
                ltr_prop
            } else {
                // 仅在 LTR 下重叠而 RTL 下分槽（如 `ps-2` 与 `pl-4`），属方向相关声明，不报告冲突。
                continue;
            };
            shadowed_slots
                .entry((bucket_id, loser.class_id))
                .or_default()
                .insert(ltr_prop);
            atomic_conflicts.push(AtomicConflict {
                bucket_id,
                ltr_prop,
                display_label,
                winner: winner.class_id,
                winner_origin_prop: winner.origin_prop,
                overridden: loser.class_id,
                overridden_origin_prop: loser.origin_prop,
            });
        }
    }

    // 折叠双方共同声明同一简写/别名（如 `p-4` vs `p-6` -> `padding`、`[inline-size:10px]` vs
    // `[inline-size:20px]` -> `inline-size`）以及窄简写全部槽位被覆盖的场景（如 `p-4` vs `px-2`
    // -> `padding-inline`），同时保留简写与具体长手间的精准冲突（如 `p-4` vs `pt-2` -> `padding-top`）。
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

        // 单槽位快速路径：同源声明优先复用源属性名（如 `inline-size`），异源输出规范槽位标签。
        if let [only] = group.as_slice() {
            let property = if only.winner_origin_prop == only.overridden_origin_prop {
                let origin_name = props[only.winner_origin_prop.0 as usize];
                let slot_count =
                    expand_shorthand_conflict_slots(origin_name).map_or(1, |s| s.len());
                if slot_count <= 1 {
                    origin_name
                } else {
                    props[only.display_label.0 as usize]
                }
            } else {
                props[only.display_label.0 as usize]
            };
            warnings.push(ClassConflictWarning {
                property: property.to_owned(),
                winner: winner_str.to_owned(),
                overridden: overridden_str.to_owned(),
                variants,
                completely_shadowed,
            });
            continue;
        }

        let mut foldable_groups: HashMap<PropId, Vec<&AtomicConflict>> = HashMap::new();
        let mut passthrough: Vec<&str> = Vec::with_capacity(group.len());
        for item in &group {
            let w_name = props[item.winner_origin_prop.0 as usize];
            let o_name = props[item.overridden_origin_prop.0 as usize];
            let w_len = expand_shorthand_conflict_slots(w_name).map_or(1, |s| s.len());
            let o_len = expand_shorthand_conflict_slots(o_name).map_or(1, |s| s.len());
            if item.winner_origin_prop == item.overridden_origin_prop {
                if w_len <= 1 {
                    passthrough.push(w_name);
                } else {
                    foldable_groups
                        .entry(item.winner_origin_prop)
                        .or_default()
                        .push(item);
                }
            } else if w_len >= 2 && w_len < o_len {
                foldable_groups
                    .entry(item.winner_origin_prop)
                    .or_default()
                    .push(item);
            } else if o_len >= 2 && o_len < w_len {
                foldable_groups
                    .entry(item.overridden_origin_prop)
                    .or_default()
                    .push(item);
            } else {
                passthrough.push(props[item.display_label.0 as usize]);
            }
        }
        for (sh_id, items) in foldable_groups {
            let sh = props[sh_id.0 as usize];
            let expected = expand_shorthand_conflict_slots(sh).unwrap_or(&[]);
            let covered: HashSet<PropId> = items.iter().map(|it| it.ltr_prop).collect();
            if covered.len() == expected.len()
                && expected
                    .iter()
                    .all(|s| prop_ids.get(s.ltr).is_some_and(|id| covered.contains(id)))
            {
                passthrough.push(sh);
            } else {
                passthrough.extend(
                    items
                        .into_iter()
                        .map(|it| props[it.display_label.0 as usize]),
                );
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

/// 将 CSS 简写与逻辑属性展开为水平 LTR / RTL 双方向物理原子槽位。
///
/// 非简写物理长手与自定义属性返回 `None`（调用方直接复用自身属性名作为单槽位）。
fn expand_shorthand_conflict_slots(prop: &str) -> Option<&'static [ConflictSlot]> {
    Some(match prop {
        // 方向无关 1:1 逻辑 -> 物理长手别名
        "inline-size" => &[alias!("width", "inline-size")],
        "block-size" => &[alias!("height", "block-size")],
        "min-inline-size" => &[alias!("min-width", "min-inline-size")],
        "max-inline-size" => &[alias!("max-width", "max-inline-size")],
        "min-block-size" => &[alias!("min-height", "min-block-size")],
        "max-block-size" => &[alias!("max-height", "max-block-size")],
        "overflow-inline" => &[alias!("overflow-x", "overflow-inline")],
        "overflow-block" => &[alias!("overflow-y", "overflow-block")],
        "overscroll-behavior-inline" => &[alias!(
            "overscroll-behavior-x",
            "overscroll-behavior-inline"
        )],
        "overscroll-behavior-block" => {
            &[alias!("overscroll-behavior-y", "overscroll-behavior-block")]
        }
        "-webkit-user-select" => &[alias!("user-select", "user-select")],
        "-webkit-box-decoration-break" => &[alias!("box-decoration-break", "box-decoration-break")],

        // 块轴逻辑长手（水平书写模式下与物理顶/底一一对应）
        "padding-block-start" => &[alias!("padding-top", "padding-block-start")],
        "padding-block-end" => &[alias!("padding-bottom", "padding-block-end")],
        "margin-block-start" => &[alias!("margin-top", "margin-block-start")],
        "margin-block-end" => &[alias!("margin-bottom", "margin-block-end")],
        "inset-block-start" => &[alias!("top", "inset-block-start")],
        "inset-block-end" => &[alias!("bottom", "inset-block-end")],
        "scroll-padding-block-start" => {
            &[alias!("scroll-padding-top", "scroll-padding-block-start")]
        }
        "scroll-padding-block-end" => {
            &[alias!("scroll-padding-bottom", "scroll-padding-block-end")]
        }
        "scroll-margin-block-start" => &[alias!("scroll-margin-top", "scroll-margin-block-start")],
        "scroll-margin-block-end" => &[alias!("scroll-margin-bottom", "scroll-margin-block-end")],
        "border-block-start-width" => &[alias!("border-top-width", "border-block-start-width")],
        "border-block-end-width" => &[alias!("border-bottom-width", "border-block-end-width")],
        "border-block-start-style" => &[alias!("border-top-style", "border-block-start-style")],
        "border-block-end-style" => &[alias!("border-bottom-style", "border-block-end-style")],
        "border-block-start-color" => &[alias!("border-top-color", "border-block-start-color")],
        "border-block-end-color" => &[alias!("border-bottom-color", "border-block-end-color")],

        // 行内轴方向相关逻辑长手（LTR / RTL 互换左右）
        "padding-inline-start" => &[dir_slot!(
            "padding-left",
            "padding-right",
            "padding-inline-start"
        )],
        "padding-inline-end" => &[dir_slot!(
            "padding-right",
            "padding-left",
            "padding-inline-end"
        )],
        "margin-inline-start" => &[dir_slot!(
            "margin-left",
            "margin-right",
            "margin-inline-start"
        )],
        "margin-inline-end" => &[dir_slot!(
            "margin-right",
            "margin-left",
            "margin-inline-end"
        )],
        "inset-inline-start" => &[dir_slot!("left", "right", "inset-inline-start")],
        "inset-inline-end" => &[dir_slot!("right", "left", "inset-inline-end")],
        "scroll-padding-inline-start" => &[dir_slot!(
            "scroll-padding-left",
            "scroll-padding-right",
            "scroll-padding-inline-start",
        )],
        "scroll-padding-inline-end" => &[dir_slot!(
            "scroll-padding-right",
            "scroll-padding-left",
            "scroll-padding-inline-end",
        )],
        "scroll-margin-inline-start" => &[dir_slot!(
            "scroll-margin-left",
            "scroll-margin-right",
            "scroll-margin-inline-start",
        )],
        "scroll-margin-inline-end" => &[dir_slot!(
            "scroll-margin-right",
            "scroll-margin-left",
            "scroll-margin-inline-end",
        )],
        "border-inline-start-width" => &[dir_slot!(
            "border-left-width",
            "border-right-width",
            "border-inline-start-width",
        )],
        "border-inline-end-width" => &[dir_slot!(
            "border-right-width",
            "border-left-width",
            "border-inline-end-width",
        )],
        "border-inline-start-style" => &[dir_slot!(
            "border-left-style",
            "border-right-style",
            "border-inline-start-style",
        )],
        "border-inline-end-style" => &[dir_slot!(
            "border-right-style",
            "border-left-style",
            "border-inline-end-style",
        )],
        "border-inline-start-color" => &[dir_slot!(
            "border-left-color",
            "border-right-color",
            "border-inline-start-color",
        )],
        "border-inline-end-color" => &[dir_slot!(
            "border-right-color",
            "border-left-color",
            "border-inline-end-color",
        )],
        "border-start-start-radius" => &[dir_slot!(
            "border-top-left-radius",
            "border-top-right-radius",
            "border-start-start-radius",
        )],
        "border-start-end-radius" => &[dir_slot!(
            "border-top-right-radius",
            "border-top-left-radius",
            "border-start-end-radius",
        )],
        "border-end-start-radius" => &[dir_slot!(
            "border-bottom-left-radius",
            "border-bottom-right-radius",
            "border-end-start-radius",
        )],
        "border-end-end-radius" => &[dir_slot!(
            "border-bottom-right-radius",
            "border-bottom-left-radius",
            "border-end-end-radius",
        )],

        // 物理与逻辑间距/定位简写
        "padding" => &[
            phys!("padding-top"),
            phys!("padding-right"),
            phys!("padding-bottom"),
            phys!("padding-left"),
        ],
        "padding-inline" => &[
            dir_slot!("padding-left", "padding-right", "padding-inline-start"),
            dir_slot!("padding-right", "padding-left", "padding-inline-end"),
        ],
        "padding-block" => &[
            alias!("padding-top", "padding-block-start"),
            alias!("padding-bottom", "padding-block-end"),
        ],
        "margin" => &[
            phys!("margin-top"),
            phys!("margin-right"),
            phys!("margin-bottom"),
            phys!("margin-left"),
        ],
        "margin-inline" => &[
            dir_slot!("margin-left", "margin-right", "margin-inline-start"),
            dir_slot!("margin-right", "margin-left", "margin-inline-end"),
        ],
        "margin-block" => &[
            alias!("margin-top", "margin-block-start"),
            alias!("margin-bottom", "margin-block-end"),
        ],
        "inset" => &[phys!("top"), phys!("right"), phys!("bottom"), phys!("left")],
        "inset-inline" => &[
            dir_slot!("left", "right", "inset-inline-start"),
            dir_slot!("right", "left", "inset-inline-end"),
        ],
        "inset-block" => &[
            alias!("top", "inset-block-start"),
            alias!("bottom", "inset-block-end"),
        ],
        "scroll-margin" => &[
            phys!("scroll-margin-top"),
            phys!("scroll-margin-right"),
            phys!("scroll-margin-bottom"),
            phys!("scroll-margin-left"),
        ],
        "scroll-margin-inline" => &[
            dir_slot!(
                "scroll-margin-left",
                "scroll-margin-right",
                "scroll-margin-inline-start"
            ),
            dir_slot!(
                "scroll-margin-right",
                "scroll-margin-left",
                "scroll-margin-inline-end"
            ),
        ],
        "scroll-margin-block" => &[
            alias!("scroll-margin-top", "scroll-margin-block-start"),
            alias!("scroll-margin-bottom", "scroll-margin-block-end"),
        ],
        "scroll-padding" => &[
            phys!("scroll-padding-top"),
            phys!("scroll-padding-right"),
            phys!("scroll-padding-bottom"),
            phys!("scroll-padding-left"),
        ],
        "scroll-padding-inline" => &[
            dir_slot!(
                "scroll-padding-left",
                "scroll-padding-right",
                "scroll-padding-inline-start",
            ),
            dir_slot!(
                "scroll-padding-right",
                "scroll-padding-left",
                "scroll-padding-inline-end",
            ),
        ],
        "scroll-padding-block" => &[
            alias!("scroll-padding-top", "scroll-padding-block-start"),
            alias!("scroll-padding-bottom", "scroll-padding-block-end"),
        ],

        // 布局、滚动与边框简写
        "gap" => &[phys!("row-gap"), phys!("column-gap")],
        "overflow" => &[phys!("overflow-x"), phys!("overflow-y")],
        "overscroll-behavior" => &[
            phys!("overscroll-behavior-x"),
            phys!("overscroll-behavior-y"),
        ],
        "place-content" => &[phys!("align-content"), phys!("justify-content")],
        "place-items" => &[phys!("align-items"), phys!("justify-items")],
        "place-self" => &[phys!("align-self"), phys!("justify-self")],
        "flex" => &[
            phys!("flex-grow"),
            phys!("flex-shrink"),
            phys!("flex-basis"),
        ],
        "grid-column" => &[phys!("grid-column-start"), phys!("grid-column-end")],
        "grid-row" => &[phys!("grid-row-start"), phys!("grid-row-end")],
        "border-radius" => &[
            phys!("border-top-left-radius"),
            phys!("border-top-right-radius"),
            phys!("border-bottom-right-radius"),
            phys!("border-bottom-left-radius"),
        ],
        "border-width" => &[
            phys!("border-top-width"),
            phys!("border-right-width"),
            phys!("border-bottom-width"),
            phys!("border-left-width"),
        ],
        "border-inline-width" => &[
            dir_slot!(
                "border-left-width",
                "border-right-width",
                "border-inline-start-width"
            ),
            dir_slot!(
                "border-right-width",
                "border-left-width",
                "border-inline-end-width"
            ),
        ],
        "border-block-width" => &[
            alias!("border-top-width", "border-block-start-width"),
            alias!("border-bottom-width", "border-block-end-width"),
        ],
        "border-style" => &[
            phys!("border-top-style"),
            phys!("border-right-style"),
            phys!("border-bottom-style"),
            phys!("border-left-style"),
        ],
        "border-inline-style" => &[
            dir_slot!(
                "border-left-style",
                "border-right-style",
                "border-inline-start-style"
            ),
            dir_slot!(
                "border-right-style",
                "border-left-style",
                "border-inline-end-style"
            ),
        ],
        "border-block-style" => &[
            alias!("border-top-style", "border-block-start-style"),
            alias!("border-bottom-style", "border-block-end-style"),
        ],
        "border-color" => &[
            phys!("border-top-color"),
            phys!("border-right-color"),
            phys!("border-bottom-color"),
            phys!("border-left-color"),
        ],
        "border-inline-color" => &[
            dir_slot!(
                "border-left-color",
                "border-right-color",
                "border-inline-start-color"
            ),
            dir_slot!(
                "border-right-color",
                "border-left-color",
                "border-inline-end-color"
            ),
        ],
        "border-block-color" => &[
            alias!("border-top-color", "border-block-start-color"),
            alias!("border-bottom-color", "border-block-end-color"),
        ],
        "border" => &[
            phys!("border-top-width"),
            phys!("border-right-width"),
            phys!("border-bottom-width"),
            phys!("border-left-width"),
            phys!("border-top-style"),
            phys!("border-right-style"),
            phys!("border-bottom-style"),
            phys!("border-left-style"),
            phys!("border-top-color"),
            phys!("border-right-color"),
            phys!("border-bottom-color"),
            phys!("border-left-color"),
        ],
        "border-top" => &[
            phys!("border-top-width"),
            phys!("border-top-style"),
            phys!("border-top-color"),
        ],
        "border-right" => &[
            phys!("border-right-width"),
            phys!("border-right-style"),
            phys!("border-right-color"),
        ],
        "border-bottom" => &[
            phys!("border-bottom-width"),
            phys!("border-bottom-style"),
            phys!("border-bottom-color"),
        ],
        "border-left" => &[
            phys!("border-left-width"),
            phys!("border-left-style"),
            phys!("border-left-color"),
        ],
        "border-inline" => &[
            dir_slot!(
                "border-left-width",
                "border-right-width",
                "border-inline-start-width"
            ),
            dir_slot!(
                "border-right-width",
                "border-left-width",
                "border-inline-end-width"
            ),
            dir_slot!(
                "border-left-style",
                "border-right-style",
                "border-inline-start-style"
            ),
            dir_slot!(
                "border-right-style",
                "border-left-style",
                "border-inline-end-style"
            ),
            dir_slot!(
                "border-left-color",
                "border-right-color",
                "border-inline-start-color"
            ),
            dir_slot!(
                "border-right-color",
                "border-left-color",
                "border-inline-end-color"
            ),
        ],
        "border-block" => &[
            alias!("border-top-width", "border-block-start-width"),
            alias!("border-bottom-width", "border-block-end-width"),
            alias!("border-top-style", "border-block-start-style"),
            alias!("border-bottom-style", "border-block-end-style"),
            alias!("border-top-color", "border-block-start-color"),
            alias!("border-bottom-color", "border-block-end-color"),
        ],
        "border-inline-start" => &[
            dir_slot!(
                "border-left-width",
                "border-right-width",
                "border-inline-start-width"
            ),
            dir_slot!(
                "border-left-style",
                "border-right-style",
                "border-inline-start-style"
            ),
            dir_slot!(
                "border-left-color",
                "border-right-color",
                "border-inline-start-color"
            ),
        ],
        "border-inline-end" => &[
            dir_slot!(
                "border-right-width",
                "border-left-width",
                "border-inline-end-width"
            ),
            dir_slot!(
                "border-right-style",
                "border-left-style",
                "border-inline-end-style"
            ),
            dir_slot!(
                "border-right-color",
                "border-left-color",
                "border-inline-end-color"
            ),
        ],
        "border-block-start" => &[
            alias!("border-top-width", "border-block-start-width"),
            alias!("border-top-style", "border-block-start-style"),
            alias!("border-top-color", "border-block-start-color"),
        ],
        "border-block-end" => &[
            alias!("border-bottom-width", "border-block-end-width"),
            alias!("border-bottom-style", "border-block-end-style"),
            alias!("border-bottom-color", "border-block-end-color"),
        ],
        "outline" => &[
            phys!("outline-width"),
            phys!("outline-style"),
            phys!("outline-color"),
        ],
        "background" => &[
            phys!("background-color"),
            phys!("background-image"),
            phys!("background-position-x"),
            phys!("background-position-y"),
            phys!("background-size"),
            phys!("background-repeat"),
            phys!("background-origin"),
            phys!("background-clip"),
            phys!("background-attachment"),
        ],
        "background-position" => &[
            phys!("background-position-x"),
            phys!("background-position-y"),
        ],
        "text-decoration" => &[
            phys!("text-decoration-line"),
            phys!("text-decoration-style"),
            phys!("text-decoration-color"),
            phys!("text-decoration-thickness"),
        ],
        "text-wrap" => &[phys!("text-wrap-mode"), phys!("text-wrap-style")],
        "white-space" => &[phys!("white-space-collapse"), phys!("text-wrap-mode")],
        "flex-flow" => &[phys!("flex-direction"), phys!("flex-wrap")],
        "grid-area" => &[
            phys!("grid-row-start"),
            phys!("grid-column-start"),
            phys!("grid-row-end"),
            phys!("grid-column-end"),
        ],
        "grid-template" => &[
            phys!("grid-template-rows"),
            phys!("grid-template-columns"),
            phys!("grid-template-areas"),
        ],
        "grid" => &[
            phys!("grid-template-rows"),
            phys!("grid-template-columns"),
            phys!("grid-template-areas"),
            phys!("grid-auto-rows"),
            phys!("grid-auto-columns"),
            phys!("grid-auto-flow"),
        ],
        "animation-range" => &[phys!("animation-range-start"), phys!("animation-range-end")],
        "mask" => &[
            phys!("mask-image"),
            phys!("mask-position"),
            phys!("mask-size"),
            phys!("mask-repeat"),
            phys!("mask-origin"),
            phys!("mask-clip"),
            phys!("mask-composite"),
            phys!("mask-mode"),
        ],
        "font" => &[
            phys!("font-style"),
            phys!("font-variant-caps"),
            phys!("font-variant-numeric"),
            phys!("font-weight"),
            phys!("font-stretch"),
            phys!("font-size"),
            phys!("line-height"),
            phys!("font-family"),
            phys!("font-feature-settings"),
            phys!("font-variation-settings"),
        ],
        "animation" => &[
            phys!("animation-name"),
            phys!("animation-duration"),
            phys!("animation-timing-function"),
            phys!("animation-delay"),
            phys!("animation-iteration-count"),
            phys!("animation-direction"),
            phys!("animation-fill-mode"),
            phys!("animation-play-state"),
            phys!("animation-timeline"),
            phys!("animation-range-start"),
            phys!("animation-range-end"),
        ],
        "transition" => &[
            phys!("transition-property"),
            phys!("transition-duration"),
            phys!("transition-timing-function"),
            phys!("transition-delay"),
            phys!("transition-behavior"),
        ],
        "columns" => &[
            phys!("column-width"),
            phys!("column-count"),
            phys!("column-height"),
            phys!("column-wrap"),
        ],
        "container" => &[phys!("container-name"), phys!("container-type")],
        "list-style" => &[
            phys!("list-style-type"),
            phys!("list-style-position"),
            phys!("list-style-image"),
        ],
        _ => return None,
    })
}
