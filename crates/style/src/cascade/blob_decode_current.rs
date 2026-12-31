//! Phase 1 `ZCS1`/`ZCI1` 的 `CURRENT` 单源门禁核验与 `required_caps` 重算（拆离自 `blob_decode.rs`）。
//!
//! 在未启用 `runtime-css` 的静态运行期二进制中：
//! - 任何携带 `RuleCondition::Supports(_)`（含 `SupportsCondition::Selector`）的载荷直接返回
//!   [`SheetParseError::UnsupportedInput`]，绝不返回 `Ok(false)` 导致 `not selector(...)` 翻转；
//! - 全部声明与关键帧的 `required_caps: u32` 在 Phase 1 无锁重算并强制与头部核对一致，杜绝伪造。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use zenui_css_value_parse::parser::{LayerOrderDecl, RuleCondition};

use super::super::blob_codec::BlobReader;
use super::super::capability::{
    CapabilityMatrix, RuleTargetContext, SelectorCheckMode, layer_unsupported_error,
};
use super::super::capability_resolve::{
    check_custom_decl_raw_for_current, check_standard_decl_header_for_current,
    check_standard_decl_parts_for_current,
};
use super::super::caps::{
    CapabilityFlags, required_caps_for_custom_value, required_caps_for_standard_parts,
};
use super::super::property::StandardProperty;
use super::super::property_syntax::check_registered_property_parts_for_current;
use super::super::sheet::SheetParseError;
use super::super::value::StagedBlobPoolEntry;
use super::super::value_helpers::{
    is_integer_sensitive_property, try_serialize_css_value_raw_bounded,
};
use super::{
    StagedDecl, StagedKeyframes, StagedProp, StagedPropertyRule, StagedRule, StagedVal, bad,
};

/// Phase 1 `CURRENT` 准入复核去重缓存（全程受 `BlobReader` 堆预算严格约束）：
/// - 每条驻留池项最多校验/序列化一次，阻断重复引用单条大池项触发的 O(N×M) CPU/分配放大；
/// - 仅被单条声明引用的池项采用用完即弃的定界临时序列化串，避免同时滞留多份大序列化串；
/// - 共享 `@supports` 块的相同叶子条件最多词法化求值一次，每次扩容与词法峰值均向 `BlobReader` 记账。
pub(super) struct CurrentValidationCache<'a> {
    custom_pool_checked: Vec<bool>,
    serialized_pool_raw: HashMap<usize, String>,
    std_pool_checked: HashSet<(usize, StandardProperty, RuleTargetContext)>,
    #[cfg(feature = "runtime-css")]
    supports_decl: HashMap<(&'a str, &'a str), bool>,
    #[cfg(feature = "runtime-css")]
    supports_sel: HashMap<&'a str, bool>,
    #[cfg(not(feature = "runtime-css"))]
    _marker: std::marker::PhantomData<&'a ()>,
}

impl<'a> CurrentValidationCache<'a> {
    pub(super) fn new(r: &mut BlobReader<'_>, pool_len: usize) -> Result<Self, SheetParseError> {
        r.charge_bytes(pool_len.saturating_mul(std::mem::size_of::<bool>()))?;
        Ok(Self {
            custom_pool_checked: vec![false; pool_len],
            serialized_pool_raw: HashMap::new(),
            std_pool_checked: HashSet::new(),
            #[cfg(feature = "runtime-css")]
            supports_decl: HashMap::new(),
            #[cfg(feature = "runtime-css")]
            supports_sel: HashMap::new(),
            #[cfg(not(feature = "runtime-css"))]
            _marker: std::marker::PhantomData,
        })
    }

    pub(super) fn check_supports_syntax_and_active(
        &mut self,
        #[cfg_attr(not(feature = "runtime-css"), allow(unused_variables))] r: &mut BlobReader<'_>,
        conditions: &'a [Arc<RuleCondition>],
    ) -> Result<bool, SheetParseError> {
        #[cfg_attr(not(feature = "runtime-css"), allow(unused_mut))]
        let mut active = true;
        for cond in conditions {
            if let RuleCondition::Supports(sup) = cond.as_ref() {
                #[cfg(feature = "runtime-css")]
                {
                    CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
                    if !CapabilityMatrix::CURRENT.evaluate_supports_current_cached(
                        r,
                        sup,
                        &mut self.supports_decl,
                        &mut self.supports_sel,
                    )? {
                        active = false;
                    }
                }
                #[cfg(not(feature = "runtime-css"))]
                {
                    let _ = sup;
                    return Err(SheetParseError::UnsupportedInput(
                        "`@supports` conditions in compiled style blobs require the `runtime-css` feature",
                    ));
                }
            }
        }
        Ok(active)
    }
}

pub(super) fn compute_staged_decl_required_caps(
    decl: StagedDecl,
    pool_entries: &[StagedBlobPoolEntry],
) -> CapabilityFlags {
    match decl.prop {
        StagedProp::Custom(_) => match decl.val {
            StagedVal::Inline(_) => CapabilityFlags::NONE,
            StagedVal::Pool(_, pidx) => {
                required_caps_for_custom_value(pool_entries[pidx].css_value())
            }
        },
        StagedProp::Standard(std_prop) => match decl.val {
            StagedVal::Inline(v) => {
                let css_val = v.to_css_value_cow();
                required_caps_for_standard_parts(std_prop, &css_val)
            }
            StagedVal::Pool(_, pidx) => {
                required_caps_for_standard_parts(std_prop, pool_entries[pidx].css_value())
            }
        },
    }
}

pub(super) fn compute_staged_sheet_required_caps(
    staged_rules: &[StagedRule],
    staged_kfs: &[StagedKeyframes],
    pool_entries: &[StagedBlobPoolEntry],
) -> CapabilityFlags {
    let mut caps = if staged_kfs.is_empty() {
        CapabilityFlags::NONE
    } else {
        CapabilityFlags::MOTION
    };
    for kf in staged_kfs {
        for stop in &kf.stops {
            for &decl in &stop.decls {
                caps = caps.union(compute_staged_decl_required_caps(decl, pool_entries));
            }
        }
    }
    for sr in staged_rules {
        for &decl in &sr.decls {
            caps = caps.union(compute_staged_decl_required_caps(decl, pool_entries));
        }
    }
    caps
}

pub(super) fn validate_staged_decl_for_current(
    r: &mut BlobReader<'_>,
    decl: StagedDecl,
    custom_names: &[&str],
    pool_entries: &[StagedBlobPoolEntry],
    pool_ref_counts: &[u8],
    target_ctx: RuleTargetContext,
    cache: &mut CurrentValidationCache<'_>,
) -> Result<(), SheetParseError> {
    match decl.prop {
        StagedProp::Custom(idx) => {
            if let StagedVal::Pool(_, pidx) = decl.val {
                if cache.custom_pool_checked[pidx] {
                    return Ok(());
                }
                let entry = &pool_entries[pidx];
                let raw = entry.raw_var_text();
                if let Some(raw_s) = raw {
                    r.check_css_tokenize_transient(raw_s, false, 1)?;
                }
                check_custom_decl_raw_for_current(custom_names[idx], raw)?;
                if let Some(author) = entry.author_raw_text()
                    && raw != Some(author)
                {
                    r.check_css_tokenize_transient(author, false, 1)?;
                    check_custom_decl_raw_for_current(custom_names[idx], Some(author))?;
                }
                cache.custom_pool_checked[pidx] = true;
            }
        }
        StagedProp::Standard(std_prop) => match decl.val {
            StagedVal::Inline(v) => {
                let css_val = v.to_css_value_cow();
                check_standard_decl_parts_for_current(std_prop, &css_val, None, target_ctx)?;
            }
            StagedVal::Pool(_, pidx) => {
                let key = (pidx, std_prop, target_ctx);
                if cache.std_pool_checked.contains(&key) {
                    return Ok(());
                }
                check_standard_decl_header_for_current(std_prop, target_ctx)?;
                let entry = &pool_entries[pidx];
                let needs_tok = is_integer_sensitive_property(std_prop);
                if let Some(raw_s) = entry.raw_var_text() {
                    if needs_tok {
                        r.check_css_tokenize_transient(raw_s, false, 1)?;
                    }
                    check_standard_decl_parts_for_current(
                        std_prop,
                        entry.css_value(),
                        Some(raw_s),
                        target_ctx,
                    )?;
                } else if let Some(cached) = cache.serialized_pool_raw.get(&pidx) {
                    if needs_tok {
                        r.check_css_tokenize_transient(cached, false, 1)?;
                    }
                    check_standard_decl_parts_for_current(
                        std_prop,
                        entry.css_value(),
                        Some(cached),
                        target_ctx,
                    )?;
                } else {
                    // 预留一半剩余预算覆盖潜在错误诊断串拷贝，阻断单值序列化峰值越过 64 MiB。
                    let max_bytes = r.remaining_budget_bytes() / 2;
                    let serialized =
                        try_serialize_css_value_raw_bounded(entry.css_value(), max_bytes)
                            .ok_or_else(|| {
                                bad("compiled style blob exceeds decoded memory budget")
                            })?;
                    if needs_tok {
                        r.check_css_tokenize_transient_with_extra(
                            &serialized,
                            false,
                            1,
                            serialized.capacity(),
                        )?;
                    }
                    check_standard_decl_parts_for_current(
                        std_prop,
                        entry.css_value(),
                        Some(&serialized),
                        target_ctx,
                    )?;
                    if pool_ref_counts[pidx] > 1 {
                        r.charge_hash_growth::<(usize, String)>(
                            cache.serialized_pool_raw.len(),
                            cache.serialized_pool_raw.capacity(),
                        )?;
                        r.charge_bytes(serialized.capacity())?;
                        cache.serialized_pool_raw.insert(pidx, serialized);
                    }
                }
                r.charge_hash_growth::<(usize, StandardProperty, RuleTargetContext)>(
                    cache.std_pool_checked.len(),
                    cache.std_pool_checked.capacity(),
                )?;
                cache.std_pool_checked.insert(key);
            }
        },
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn validate_staged_sheet_for_current(
    r: &mut BlobReader<'_>,
    layer_order: &[LayerOrderDecl],
    staged_kfs: &[StagedKeyframes],
    staged_props: &[StagedPropertyRule],
    staged_rules: &[StagedRule],
    custom_names: &[&str],
    pool_entries: &[StagedBlobPoolEntry],
    pool_ref_counts: &[u8],
    selector_mode: SelectorCheckMode,
) -> Result<(), SheetParseError> {
    if !layer_order.is_empty() {
        return Err(layer_unsupported_error().into());
    }
    let mut cache = CurrentValidationCache::new(r, pool_entries.len())?;
    for kf in staged_kfs {
        if !cache.check_supports_syntax_and_active(r, &kf.conditions)? {
            return Err(bad(
                "unpruned inactive `@supports` keyframes in checked_current compiled style blob",
            ));
        }
        if kf.layer.is_some() {
            return Err(layer_unsupported_error().into());
        }
        for cond in kf.conditions.iter() {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        for stop in &kf.stops {
            for &decl in &stop.decls {
                if decl.important {
                    return Err(bad("`!important` is not allowed in `@keyframes`"));
                }
                validate_staged_decl_for_current(
                    r,
                    decl,
                    custom_names,
                    pool_entries,
                    pool_ref_counts,
                    RuleTargetContext::INLINE,
                    &mut cache,
                )?;
            }
        }
    }
    for sp in staged_props {
        if !cache.check_supports_syntax_and_active(r, &sp.conditions)? {
            return Err(bad(
                "unpruned inactive `@supports` property rule in checked_current compiled style blob",
            ));
        }
        if sp.layer.is_some() {
            return Err(layer_unsupported_error().into());
        }
        for cond in sp.conditions.iter() {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        if let Some(iv) = sp.initial_value.as_deref() {
            r.check_css_tokenize_transient(iv, true, 3)?;
        }
        check_registered_property_parts_for_current(
            custom_names[sp.prop_idx],
            &sp.syntax,
            sp.initial_value.as_deref(),
        )?;
    }
    for sr in staged_rules {
        if !cache.check_supports_syntax_and_active(r, &sr.conditions)? {
            return Err(bad(
                "unpruned inactive `@supports` style rule in checked_current compiled style blob",
            ));
        }
        if sr.layer.is_some() {
            return Err(layer_unsupported_error().into());
        }
        for cond in sr.conditions.iter() {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        if !sr.match_subject_directly {
            CapabilityMatrix::CURRENT.check_selector_list_with_mode(&sr.selector, selector_mode)?;
        }
        let target_ctx =
            RuleTargetContext::from_rule(&sr.conditions, &sr.selector, sr.match_subject_directly);
        for &decl in &sr.decls {
            validate_staged_decl_for_current(
                r,
                decl,
                custom_names,
                pool_entries,
                pool_ref_counts,
                target_ctx,
                &mut cache,
            )?;
        }
    }
    Ok(())
}
