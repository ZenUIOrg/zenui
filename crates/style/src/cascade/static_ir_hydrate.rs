//! 类型化静态级联 IR（`ZCT1`）O(N) 迭代水合器（单一真值源校验、两阶段原子提交）。
//!
//! 复用于静态编译生成的 [`StaticSheet`] / [`StaticInlineDecls`] 以及编译期自检的拥有所有权视图：
//! - 零样式表解析器（`zenui-css-parse`），零调用栈递归；
//! - 显式执行节点 + 子树堆字节双维度先计费后分配预算、全表引用性与无重检查（零未引用全局池写入）；
//! - 复用 `raw_ast_verify` 与 `zenui-css-value-parse` 单一真值源校验原文↔AST 严格等价、
//!   `CURRENT` `@property` 与 `@theme default` 合法性、[`standard_property_status`] 白名单、
//!   单源 [`check_selector_list_with_mode`] 门禁与 O(N+M) 缓存式 `required_caps` 复算；
//! - Phase 2 复用固定锁序三池原子提交（`PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`），
//!   任一失败保证全局池零写入。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use zenui_css_ir::at_rule::{
    ContainerQueryList, MAX_KEYFRAME_DECLS_PER_RULE, MAX_KEYFRAME_OFFSETS_PER_STOP,
    MAX_KEYFRAME_STOPS, MAX_PARSED_RULES_PER_SHEET,
};
use zenui_css_ir::parser::RuleCondition;
use zenui_css_ir::selector::{PseudoClass, SelectorList, SimpleSelector};
use zenui_css_ir::value::CssValue;
use zenui_css_value_parse::at_rule::render_tokens_raw;
use zenui_css_value_parse::value::named_color_by_index;

use super::InlineDecl;
use super::capability::{CapabilityMatrix, RuleTargetContext, SelectorCheckMode};
use super::capability_conditions::check_rule_condition;
use super::capability_props::standard_property_status;
use super::capability_resolve::{
    check_custom_decl_raw_for_current, check_standard_decl_header_for_current,
    check_standard_decl_parts_for_current,
};
use super::capability_selectors::check_selector_list_with_mode;
use super::caps::{
    CapPredicate, CapabilityFlags, css_value_contains_dashed_border_style,
    css_value_contains_gradient, css_value_contains_grid_display, required_caps_for_decl,
    required_caps_for_property_initial_value, required_caps_for_standard_with,
    required_caps_for_theme_default,
};
use super::deps::StagedRelationCompounds;
use super::property::{
    CustomPropId, InternCapacityError, MAX_INTERNED_NAME_BYTES, MAX_INTERNED_PROPERTIES,
    PropertyId, StandardProperty,
};
use super::property_syntax::check_registered_property_parts_for_current;
use super::raw_ast_verify::{
    DecodeByteBudget, check_tokens_match_css_value, tokenize_and_validate_custom_raw,
    validate_canonical_css_raw_matches_value,
};
use super::sheet::{
    CompiledPropertyRule, CompiledRule, CompiledSheet, CompiledSheetData, KeyframeStopDef,
    KeyframesDef, RegisteredProperty, SheetParseError, next_sheet_identity_id,
};
use super::sheet_descendant::{
    build_rule_descendant_filter_budgeted, finalize_compiled_rules_with_precomputed_filters,
};
use super::static_ir::{
    StaticCalc, StaticCond, StaticContainerNode, StaticDecl, StaticDeclVal, StaticInlineDecls,
    StaticKeyframe, StaticKfStop, StaticMediaNode, StaticPoolEntry, StaticPropId, StaticPropRule,
    StaticRule, StaticSelNode, StaticSheet, StaticSyntaxNode, StaticThemeDefault, StaticVal,
};
use super::static_ir_hydrate_conds::{
    HydratedContainer, HydratedMedia, HydratedSel, hydrate_container_nodes, hydrate_media_nodes,
    hydrate_selectors, hydrate_syntax_nodes,
};
use super::static_ir_hydrate_nodes::{
    HydrateBudget, MAX_HYDRATED_TREE_NODES, bad_static, hydrate_values_and_calcs, opt_str_at,
    str_at, u32_slice,
};
use super::value::{
    CompactColor, Decl, DeclInternError, F32Bits, MAX_INTERNED_VALUE_BYTES, MAX_INTERNED_VALUES,
    NamedColorId, StagedBlobPoolEntry, Value, css_value_contains_attr, css_value_contains_var,
};
use super::value_helpers::{is_integer_sensitive_property, try_serialize_css_value_raw_bounded};
use super::viewport_deps::extract_sheet_viewport_media_deps;

/// 借用视图，使 `&StaticSheet` 与编译期拥有所有权的 `OwnedStaticSheet` 共享单一水合实现。
pub(super) struct StaticSheetView<'a> {
    pub(super) required_caps: u32,
    pub(super) strings: &'a [&'a str],
    pub(super) f64s: &'a [f64],
    pub(super) u32s: &'a [u32],
    pub(super) calc_nodes: &'a [StaticCalc],
    pub(super) val_nodes: &'a [StaticVal],
    pub(super) pool_entries: &'a [StaticPoolEntry],
    pub(super) custom_props: &'a [u32],
    pub(super) decls: &'a [StaticDecl],
    pub(super) sel_nodes: &'a [StaticSelNode],
    pub(super) media_nodes: &'a [StaticMediaNode],
    pub(super) container_nodes: &'a [StaticContainerNode],
    pub(super) conditions: &'a [StaticCond],
    pub(super) syntax_nodes: &'a [StaticSyntaxNode],
    pub(super) rules: &'a [StaticRule],
    pub(super) properties: &'a [StaticPropRule],
    pub(super) kf_stops: &'a [StaticKfStop],
    pub(super) keyframes: &'a [StaticKeyframe],
    pub(super) hooks: &'a [u32],
    pub(super) theme_defaults: &'a [StaticThemeDefault],
}

impl StaticSheet {
    fn as_view(&self) -> StaticSheetView<'static> {
        StaticSheetView {
            required_caps: self.required_caps,
            strings: self.strings,
            f64s: self.f64s,
            u32s: self.u32s,
            calc_nodes: self.calc_nodes,
            val_nodes: self.val_nodes,
            pool_entries: self.pool_entries,
            custom_props: self.custom_props,
            decls: self.decls,
            sel_nodes: self.sel_nodes,
            media_nodes: self.media_nodes,
            container_nodes: self.container_nodes,
            conditions: self.conditions,
            syntax_nodes: self.syntax_nodes,
            rules: self.rules,
            properties: self.properties,
            kf_stops: self.kf_stops,
            keyframes: self.keyframes,
            hooks: self.hooks,
            theme_defaults: self.theme_defaults,
        }
    }
}

/// 借用视图，使 `&StaticInlineDecls` 与拥有所有权的 `OwnedStaticInlineDecls` 共享单一水合实现。
pub(super) struct StaticInlineView<'a> {
    pub(super) required_caps: u32,
    pub(super) strings: &'a [&'a str],
    pub(super) f64s: &'a [f64],
    pub(super) u32s: &'a [u32],
    pub(super) calc_nodes: &'a [StaticCalc],
    pub(super) val_nodes: &'a [StaticVal],
    pub(super) pool_entries: &'a [StaticPoolEntry],
    pub(super) custom_props: &'a [u32],
    pub(super) decls: &'a [StaticDecl],
}

impl StaticInlineDecls {
    fn as_view(&self) -> StaticInlineView<'static> {
        StaticInlineView {
            required_caps: self.required_caps,
            strings: self.strings,
            f64s: self.f64s,
            u32s: self.u32s,
            calc_nodes: self.calc_nodes,
            val_nodes: self.val_nodes,
            pool_entries: self.pool_entries,
            custom_props: self.custom_props,
            decls: self.decls,
        }
    }
}

fn validate_f32_bits(bits: u32) -> Result<F32Bits, SheetParseError> {
    let f = f32::from_bits(bits);
    F32Bits::from_f64_exact(f64::from(f))
        .ok_or(SheetParseError::Intern(DeclInternError::NonFiniteNumber))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PoolValKind {
    Ident,
    Var,
    Calc,
    Complex,
    ForbiddenStandard,
}

struct PreparedStaticTables<'a> {
    custom_names: Vec<&'a str>,
    pool_entries: Vec<StagedBlobPoolEntry>,
    pool_is_custom: Vec<bool>,
    pool_val_kind: Vec<PoolValKind>,
    pool_val_idx: Vec<usize>,
    pool_raw_str: Vec<Option<&'a str>>,
    pool_author_str: Vec<Option<&'a str>>,
    vals: Vec<CssValue>,
    val_sizes: Vec<usize>,
    val_bytes: Vec<usize>,
}

fn is_canonical_scope_selector(selector: &SelectorList) -> bool {
    if selector.selectors.len() != 1 {
        return false;
    }
    let complex = &selector.selectors[0];
    complex.tail.is_empty()
        && complex.head.element.is_none()
        && complex.head.pseudo_element.is_none()
        && complex.head.simples.as_slice() == [SimpleSelector::PseudoClass(PseudoClass::Scope)]
}

#[inline]
fn target_ctx_bits(ctx: RuleTargetContext) -> u8 {
    u8::from(ctx.has_dynamic_condition) | (u8::from(ctx.targets_generated_pseudo) << 1)
}

#[allow(clippy::too_many_arguments)]
fn prepare_static_common<'a>(
    strings: &[&'a str],
    f64s: &[f64],
    u32s: &[u32],
    calc_nodes: &[StaticCalc],
    val_nodes: &[StaticVal],
    pool_entries_ir: &[StaticPoolEntry],
    custom_props_ir: &[u32],
    budget: &mut HydrateBudget,
) -> Result<PreparedStaticTables<'a>, SheetParseError> {
    if custom_props_ir.len() > MAX_INTERNED_PROPERTIES
        || custom_props_ir.len() > MAX_HYDRATED_TREE_NODES
        || pool_entries_ir.len() > MAX_INTERNED_VALUES
        || pool_entries_ir.len() > MAX_HYDRATED_TREE_NODES
    {
        return Err(bad_static("static IR pool/custom table exceeds budget"));
    }
    budget.charge_bytes(
        custom_props_ir
            .len()
            .saturating_mul(std::mem::size_of::<&str>().saturating_add(72))
            .saturating_add(
                pool_entries_ir
                    .len()
                    .saturating_mul(std::mem::size_of::<StagedBlobPoolEntry>().saturating_add(48)),
            ),
    )?;
    let mut custom_names = Vec::with_capacity(custom_props_ir.len());
    let mut seen_custom: HashSet<&'a str> = HashSet::with_capacity(custom_props_ir.len());
    for &sidx in custom_props_ir {
        let name = str_at(strings, sidx)?;
        if name.len() > MAX_INTERNED_NAME_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
                InternCapacityError,
            )));
        }
        if !PropertyId::is_valid_custom_name(name) {
            return Err(bad_static("invalid custom property name in static IR"));
        }
        if !seen_custom.insert(name) {
            return Err(bad_static("duplicate custom property name in static IR"));
        }
        budget.charge_nodes(1)?;
        budget.charge_bytes(name.len())?;
        custom_names.push(name);
    }
    let super::static_ir_hydrate_nodes::HydratedValues {
        vals,
        sizes: val_sizes,
        bytes: val_bytes,
        has_unescaped_raw: val_has_raw,
    } = hydrate_values_and_calcs(strings, f64s, u32s, calc_nodes, val_nodes, budget)?;

    let mut pool_entries = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_is_custom = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_val_kind = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_val_idx = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_raw_str = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_author_str = Vec::with_capacity(pool_entries_ir.len());

    for &entry in pool_entries_ir {
        match entry {
            StaticPoolEntry::Css { val, raw } => {
                let vi = val as usize;
                let Some(val_ref) = vals.get(vi) else {
                    return Err(bad_static("pool val index out of bounds in static IR"));
                };
                let raw_opt = opt_str_at(strings, raw)?;
                if let Some(r) = raw_opt
                    && r.len() > MAX_INTERNED_VALUE_BYTES
                {
                    return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                }
                let clone_bytes = val_bytes[vi].saturating_add(
                    raw_opt.map_or(32, |r| r.len().saturating_mul(2).saturating_add(32)),
                );
                budget.charge_nodes(val_sizes[vi])?;
                budget.charge_bytes(clone_bytes)?;
                if let Some(r) = raw_opt {
                    validate_canonical_css_raw_matches_value(budget, r, val_ref)?;
                } else {
                    if val_has_raw[vi] {
                        return Err(bad_static(
                            "unexpected RawTokens on raw-less standard pool entry in static IR",
                        ));
                    }
                    if css_value_contains_var(val_ref) || css_value_contains_attr(val_ref) {
                        return Err(bad_static(
                            "pooled var()/attr() value requires canonical raw text in static IR",
                        ));
                    }
                }
                let kind = match val_ref {
                    CssValue::Ident(_) => PoolValKind::Ident,
                    CssValue::Var { .. } => PoolValKind::Var,
                    CssValue::Calc(_) => PoolValKind::Calc,
                    CssValue::Empty | CssValue::Wide(_) => PoolValKind::ForbiddenStandard,
                    _ => PoolValKind::Complex,
                };
                let staged = StagedBlobPoolEntry::prepare_css(val_ref.clone(), raw_opt)?;
                let raw_len = raw_opt.map_or(0, str::len);
                budget.charge_bytes(
                    staged
                        .encoded_key_len()
                        .saturating_sub(raw_len)
                        .saturating_add(staged.direct_var_bytes()),
                )?;
                pool_entries.push(staged);
                pool_is_custom.push(false);
                pool_val_kind.push(kind);
                pool_val_idx.push(vi);
                pool_raw_str.push(raw_opt);
                pool_author_str.push(None);
            }
            StaticPoolEntry::Custom { val, raw, author } => {
                let vi = val as usize;
                let Some(val_ref) = vals.get(vi) else {
                    return Err(bad_static("custom pool val index out of bounds"));
                };
                if matches!(val_ref, CssValue::Empty | CssValue::Wide(_)) {
                    return Err(bad_static(
                        "empty or CSS-wide custom property must use inline Value in static IR",
                    ));
                }
                let raw_s = str_at(strings, raw)?;
                let author_s = str_at(strings, author)?;
                if raw_s.len() > MAX_INTERNED_VALUE_BYTES
                    || author_s.len() > MAX_INTERNED_VALUE_BYTES
                {
                    return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                }
                let est = val_bytes[vi].saturating_add(
                    raw_s
                        .len()
                        .saturating_add(author_s.len())
                        .saturating_mul(2)
                        .saturating_add(64),
                );
                budget.charge_nodes(val_sizes[vi])?;
                budget.charge_bytes(est)?;
                if author_s != raw_s {
                    budget.check_css_tokenize_transient(author_s, false, 2)?;
                    let author_tokens = tokenize_and_validate_custom_raw(author_s)?;
                    if render_tokens_raw(&author_tokens) != raw_s {
                        return Err(bad_static(
                            "custom property author_raw disagrees with canonical raw in static IR",
                        ));
                    }
                }
                budget.check_css_tokenize_transient(raw_s, true, 3)?;
                let raw_tokens = tokenize_and_validate_custom_raw(raw_s)?;
                if render_tokens_raw(&raw_tokens) != raw_s {
                    return Err(bad_static(
                        "non-canonical custom property raw text in static IR",
                    ));
                }
                check_tokens_match_css_value(raw_s, &raw_tokens, val_ref, false)?;
                drop(raw_tokens);
                let staged = StagedBlobPoolEntry::prepare_custom(val_ref.clone(), raw_s, author_s)?;
                let extra_key = staged
                    .encoded_key_len()
                    .saturating_sub(raw_s.len().saturating_add(author_s.len()));
                budget.charge_bytes(extra_key)?;
                pool_entries.push(staged);
                pool_is_custom.push(true);
                pool_val_kind.push(PoolValKind::Complex);
                pool_val_idx.push(vi);
                pool_raw_str.push(Some(raw_s));
                pool_author_str.push(Some(author_s));
            }
        }
    }
    Ok(PreparedStaticTables {
        custom_names,
        pool_entries,
        pool_is_custom,
        pool_val_kind,
        pool_val_idx,
        pool_raw_str,
        pool_author_str,
        vals,
        val_sizes,
        val_bytes,
    })
}

fn validate_static_decl(
    decl: StaticDecl,
    prepared: &PreparedStaticTables<'_>,
) -> Result<(), SheetParseError> {
    match decl.prop {
        StaticPropId::Std(p) => {
            if !standard_property_status(p).is_supported() {
                return Err(bad_static(
                    "unsupported standard property rejected in CURRENT static IR",
                ));
            }
            match decl.val {
                StaticDeclVal::Empty => {
                    return Err(bad_static(
                        "standard property declaration cannot carry Value::Empty in static IR",
                    ));
                }
                StaticDeclVal::Wide(_) | StaticDeclVal::CurrentColor => {}
                StaticDeclVal::Num(b) | StaticDeclVal::Pct(b) | StaticDeclVal::Dim(b, _) => {
                    let _ = validate_f32_bits(b)?;
                }
                StaticDeclVal::Ratio(n, d) => {
                    let _ = validate_f32_bits(n)?;
                    let _ = validate_f32_bits(d)?;
                }
                StaticDeclVal::Srgba(_) | StaticDeclVal::SysColor(_) => {}
                StaticDeclVal::NamedColor(idx) => {
                    if named_color_by_index(idx).is_none() {
                        return Err(bad_static("invalid NamedColor index in static IR"));
                    }
                }
                StaticDeclVal::Ident(pi)
                | StaticDeclVal::Var(pi)
                | StaticDeclVal::Calc(pi)
                | StaticDeclVal::Complex(pi) => {
                    let idx = pi as usize;
                    if idx >= prepared.pool_is_custom.len() || prepared.pool_is_custom[idx] {
                        return Err(bad_static(
                            "standard decl references missing or custom pool entry",
                        ));
                    }
                    let kind = prepared.pool_val_kind[idx];
                    let tag_ok = match decl.val {
                        StaticDeclVal::Ident(_) => {
                            kind == PoolValKind::Ident && prepared.pool_raw_str[idx].is_none()
                        }
                        StaticDeclVal::Var(_) => kind == PoolValKind::Var,
                        StaticDeclVal::Calc(_) => kind == PoolValKind::Calc,
                        StaticDeclVal::Complex(_) => kind == PoolValKind::Complex,
                        _ => false,
                    };
                    if !tag_ok {
                        return Err(bad_static(
                            "StaticDeclVal tag does not match pooled CssValue variant",
                        ));
                    }
                }
                StaticDeclVal::CustomRaw(_) => {
                    return Err(bad_static("standard decl cannot hold CustomRaw value"));
                }
            }
        }
        StaticPropId::Custom(cidx) => {
            if (cidx as usize) >= prepared.custom_names.len() {
                return Err(bad_static("custom prop index out of bounds in static IR"));
            }
            match decl.val {
                StaticDeclVal::Empty | StaticDeclVal::Wide(_) => {}
                StaticDeclVal::CustomRaw(pi) => {
                    let idx = pi as usize;
                    if idx >= prepared.pool_is_custom.len() || !prepared.pool_is_custom[idx] {
                        return Err(bad_static(
                            "custom decl references missing or non-custom pool entry",
                        ));
                    }
                }
                _ => {
                    return Err(bad_static(
                        "custom decl must use Empty, Wide, or CustomRaw in static IR",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn mark_decl_refs(decl: StaticDecl, used_custom: &mut [bool], used_pool: &mut [u8]) {
    if let StaticPropId::Custom(cidx) = decl.prop {
        used_custom[cidx as usize] = true;
    }
    match decl.val {
        StaticDeclVal::Ident(pi)
        | StaticDeclVal::Var(pi)
        | StaticDeclVal::Calc(pi)
        | StaticDeclVal::Complex(pi)
        | StaticDeclVal::CustomRaw(pi) => {
            let slot = &mut used_pool[pi as usize];
            *slot = slot.saturating_add(1).min(2);
        }
        _ => {}
    }
}

/// 单源 ADR-0086 Tier-A（`CURRENT`）声明校验（按 `(pool_idx, prop, target_ctx)` 记忆化，
/// 与 `CurrentValidationCache` 对齐：有界序列化 + 哈希扩容记账，严格 O(N + M)）。
struct StaticCurrentMemo {
    std_checked: HashSet<(u32, StandardProperty, u8)>,
    serialized_pool_raw: HashMap<usize, String>,
    custom_checked: Vec<bool>,
}

impl StaticCurrentMemo {
    fn new(budget: &mut HydrateBudget, pool_len: usize) -> Result<Self, SheetParseError> {
        budget.charge_bytes(pool_len.saturating_mul(std::mem::size_of::<bool>()))?;
        Ok(Self {
            std_checked: HashSet::new(),
            serialized_pool_raw: HashMap::new(),
            custom_checked: vec![false; pool_len],
        })
    }

    fn check_decl(
        &mut self,
        budget: &mut HydrateBudget,
        sd: StaticDecl,
        target_ctx: RuleTargetContext,
        prepared: &PreparedStaticTables<'_>,
        pool_ref_counts: &[u8],
    ) -> Result<(), SheetParseError> {
        match sd.prop {
            StaticPropId::Custom(cidx) => {
                if let StaticDeclVal::CustomRaw(pi) = sd.val {
                    let idx = pi as usize;
                    if !self.custom_checked[idx] {
                        let name = prepared.custom_names[cidx as usize];
                        let raw = prepared.pool_raw_str[idx];
                        let author = prepared.pool_author_str[idx];
                        if let Some(raw_s) = raw {
                            budget.check_css_tokenize_transient(raw_s, false, 1)?;
                        }
                        check_custom_decl_raw_for_current(name, raw)?;
                        if let Some(author_s) = author
                            && raw != Some(author_s)
                        {
                            budget.check_css_tokenize_transient(author_s, false, 1)?;
                            check_custom_decl_raw_for_current(name, Some(author_s))?;
                        }
                        self.custom_checked[idx] = true;
                    }
                }
            }
            StaticPropId::Std(std_prop) => match sd.val {
                StaticDeclVal::Ident(pi)
                | StaticDeclVal::Var(pi)
                | StaticDeclVal::Calc(pi)
                | StaticDeclVal::Complex(pi) => {
                    let key = (pi, std_prop, target_ctx_bits(target_ctx));
                    if self.std_checked.contains(&key) {
                        return Ok(());
                    }
                    check_standard_decl_header_for_current(std_prop, target_ctx)?;
                    let idx = pi as usize;
                    let css_val = &prepared.vals[prepared.pool_val_idx[idx]];
                    let needs_tok = is_integer_sensitive_property(std_prop);
                    if let Some(raw_s) = prepared.pool_raw_str[idx] {
                        if needs_tok {
                            budget.check_css_tokenize_transient(raw_s, false, 1)?;
                        }
                        check_standard_decl_parts_for_current(
                            std_prop,
                            css_val,
                            Some(raw_s),
                            target_ctx,
                        )?;
                    } else if let Some(cached) = self.serialized_pool_raw.get(&idx) {
                        if needs_tok {
                            budget.check_css_tokenize_transient(cached, false, 1)?;
                        }
                        check_standard_decl_parts_for_current(
                            std_prop,
                            css_val,
                            Some(cached),
                            target_ctx,
                        )?;
                    } else {
                        let max_bytes = budget.remaining_budget_bytes() / 2;
                        let serialized = try_serialize_css_value_raw_bounded(css_val, max_bytes)
                            .ok_or_else(|| bad_static("static IR hydrated byte budget exceeded"))?;
                        if needs_tok {
                            budget.check_css_tokenize_transient_with_extra(
                                &serialized,
                                false,
                                1,
                                serialized.capacity(),
                            )?;
                        }
                        check_standard_decl_parts_for_current(
                            std_prop,
                            css_val,
                            Some(&serialized),
                            target_ctx,
                        )?;
                        if pool_ref_counts[idx] > 1 {
                            budget.charge_hash_growth::<(usize, String)>(
                                self.serialized_pool_raw.len(),
                                self.serialized_pool_raw.capacity(),
                            )?;
                            budget.charge_bytes(serialized.capacity())?;
                            self.serialized_pool_raw.insert(idx, serialized);
                        }
                    }
                    budget.charge_hash_growth::<(u32, StandardProperty, u8)>(
                        self.std_checked.len(),
                        self.std_checked.capacity(),
                    )?;
                    self.std_checked.insert(key);
                }
                inline_val => {
                    let val = match inline_val {
                        StaticDeclVal::Empty => Value::Empty,
                        StaticDeclVal::Wide(kw) => Value::Wide(kw),
                        StaticDeclVal::Num(b) => Value::Number(
                            F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
                        ),
                        StaticDeclVal::Pct(b) => Value::Percentage(
                            F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
                        ),
                        StaticDeclVal::Dim(b, u) => Value::Dimension(
                            F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
                            u,
                        ),
                        StaticDeclVal::Srgba(rgba) => Value::Color(CompactColor::Srgba(rgba)),
                        StaticDeclVal::NamedColor(idx) => Value::Color(CompactColor::Named(
                            NamedColorId::from_raw_index(idx).expect("validated"),
                        )),
                        StaticDeclVal::CurrentColor => Value::Color(CompactColor::CurrentColor),
                        StaticDeclVal::SysColor(s) => Value::Color(CompactColor::System(s)),
                        StaticDeclVal::Ratio(n, d) => Value::Ratio(
                            F32Bits::from_f64_exact(f64::from(f32::from_bits(n))).expect("finite"),
                            F32Bits::from_f64_exact(f64::from(f32::from_bits(d))).expect("finite"),
                        ),
                        _ => unreachable!("pooled variants handled above"),
                    };
                    let css_val = val.to_css_value_cow();
                    check_standard_decl_parts_for_current(std_prop, &css_val, None, target_ctx)?;
                }
            },
        }
        Ok(())
    }
}

fn materialize_decl(
    decl: StaticDecl,
    custom_ids: &[CustomPropId],
    pool_ids: &[super::value::ValuePoolId],
) -> Decl {
    let property = match decl.prop {
        StaticPropId::Std(p) => PropertyId::Standard(p),
        StaticPropId::Custom(cidx) => PropertyId::Custom(custom_ids[cidx as usize]),
    };
    let value = match decl.val {
        StaticDeclVal::Empty => Value::Empty,
        StaticDeclVal::Wide(kw) => Value::Wide(kw),
        StaticDeclVal::Num(b) => {
            Value::Number(F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"))
        }
        StaticDeclVal::Pct(b) => Value::Percentage(
            F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
        ),
        StaticDeclVal::Dim(b, u) => Value::Dimension(
            F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
            u,
        ),
        StaticDeclVal::Srgba(rgba) => Value::Color(CompactColor::Srgba(rgba)),
        StaticDeclVal::NamedColor(idx) => Value::Color(CompactColor::Named(
            NamedColorId::from_raw_index(idx).expect("validated named color index"),
        )),
        StaticDeclVal::CurrentColor => Value::Color(CompactColor::CurrentColor),
        StaticDeclVal::SysColor(s) => Value::Color(CompactColor::System(s)),
        StaticDeclVal::Ratio(n, d) => Value::Ratio(
            F32Bits::from_f64_exact(f64::from(f32::from_bits(n))).expect("finite"),
            F32Bits::from_f64_exact(f64::from(f32::from_bits(d))).expect("finite"),
        ),
        StaticDeclVal::Ident(pi) => Value::Ident(pool_ids[pi as usize]),
        StaticDeclVal::Var(pi) => Value::Var(pool_ids[pi as usize]),
        StaticDeclVal::Calc(pi) => Value::Calc(pool_ids[pi as usize]),
        StaticDeclVal::Complex(pi) => Value::Complex(pool_ids[pi as usize]),
        StaticDeclVal::CustomRaw(pi) => Value::CustomRaw(pool_ids[pi as usize]),
    };
    Decl {
        property,
        value,
        important: decl.important,
    }
}

/// 按 `pool_entries` 下标惰性缓存 4 类能力谓词，保证整张表 `required_caps` 复算严格 O(N + M)。
struct StaticPoolCapsCache {
    bits: Vec<u8>,
}

impl StaticPoolCapsCache {
    fn new(budget: &mut HydrateBudget, pool_len: usize) -> Result<Self, SheetParseError> {
        budget.charge_bytes(pool_len)?;
        Ok(Self {
            bits: vec![0u8; pool_len],
        })
    }

    fn query(&mut self, pidx: usize, val: &CssValue, pred: CapPredicate) -> bool {
        let shift = match pred {
            CapPredicate::Attr => 0,
            CapPredicate::Gradient => 2,
            CapPredicate::DashedBorderStyle => 4,
            CapPredicate::GridDisplay => 6,
        };
        let state = (self.bits[pidx] >> shift) & 0b11;
        if state != 0 {
            return state == 2;
        }
        let ans = match pred {
            CapPredicate::Attr => css_value_contains_attr(val),
            CapPredicate::Gradient => css_value_contains_gradient(val),
            CapPredicate::DashedBorderStyle => css_value_contains_dashed_border_style(val),
            CapPredicate::GridDisplay => css_value_contains_grid_display(val),
        };
        self.bits[pidx] |= (if ans { 2u8 } else { 1u8 }) << shift;
        ans
    }
}

fn required_caps_for_static_decl(
    decl: StaticDecl,
    pool_entries: &[StaticPoolEntry],
    vals: &[CssValue],
    cache: &mut StaticPoolCapsCache,
) -> CapabilityFlags {
    match decl.prop {
        StaticPropId::Custom(_) => match decl.val {
            StaticDeclVal::CustomRaw(pi) => {
                let idx = pi as usize;
                if let Some(StaticPoolEntry::Custom { val, .. }) = pool_entries.get(idx)
                    && let Some(css) = vals.get(*val as usize)
                {
                    return if cache.query(idx, css, CapPredicate::Attr) {
                        CapabilityFlags::CSS_ATTR
                    } else {
                        CapabilityFlags::NONE
                    };
                }
                CapabilityFlags::NONE
            }
            _ => CapabilityFlags::NONE,
        },
        StaticPropId::Std(std_prop) => match decl.val {
            StaticDeclVal::Ident(pi)
            | StaticDeclVal::Var(pi)
            | StaticDeclVal::Calc(pi)
            | StaticDeclVal::Complex(pi) => {
                let idx = pi as usize;
                if let Some(StaticPoolEntry::Css { val, .. }) = pool_entries.get(idx)
                    && let Some(css) = vals.get(*val as usize)
                {
                    return required_caps_for_standard_with(std_prop, css, |pred| {
                        cache.query(idx, css, pred)
                    });
                }
                CapabilityFlags::NONE
            }
            inline_val => {
                let value = match inline_val {
                    StaticDeclVal::Empty => Value::Empty,
                    StaticDeclVal::Wide(kw) => Value::Wide(kw),
                    StaticDeclVal::Num(b) => Value::Number(
                        F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
                    ),
                    StaticDeclVal::Pct(b) => Value::Percentage(
                        F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
                    ),
                    StaticDeclVal::Dim(b, u) => Value::Dimension(
                        F32Bits::from_f64_exact(f64::from(f32::from_bits(b))).expect("finite"),
                        u,
                    ),
                    StaticDeclVal::Srgba(rgba) => Value::Color(CompactColor::Srgba(rgba)),
                    StaticDeclVal::NamedColor(idx) => {
                        let Some(id) = NamedColorId::from_raw_index(idx) else {
                            return CapabilityFlags::NONE;
                        };
                        Value::Color(CompactColor::Named(id))
                    }
                    StaticDeclVal::CurrentColor => Value::Color(CompactColor::CurrentColor),
                    StaticDeclVal::SysColor(s) => Value::Color(CompactColor::System(s)),
                    StaticDeclVal::Ratio(n, d) => Value::Ratio(
                        F32Bits::from_f64_exact(f64::from(f32::from_bits(n))).expect("finite"),
                        F32Bits::from_f64_exact(f64::from(f32::from_bits(d))).expect("finite"),
                    ),
                    _ => return CapabilityFlags::NONE,
                };
                required_caps_for_decl(Decl {
                    property: PropertyId::Standard(std_prop),
                    value,
                    important: decl.important,
                })
            }
        },
    }
}

/// 将类型化静态样式表 [`StaticSheet`] 水合为 [`CompiledSheet`]（两阶段原子提交）。
pub(crate) fn hydrate_static_sheet(
    sheet: &StaticSheet,
    mode: SelectorCheckMode,
) -> Result<CompiledSheet, SheetParseError> {
    hydrate_static_sheet_view(&sheet.as_view(), mode)
}

pub(super) fn hydrate_static_sheet_view(
    sheet: &StaticSheetView<'_>,
    mode: SelectorCheckMode,
) -> Result<CompiledSheet, SheetParseError> {
    if (sheet.required_caps & !CapabilityFlags::ALL_KNOWN_MASK) != 0 {
        return Err(bad_static("unknown capability flag bits in StaticSheet"));
    }
    if sheet.rules.len() > MAX_PARSED_RULES_PER_SHEET
        || sheet.properties.len() > MAX_PARSED_RULES_PER_SHEET
        || sheet.keyframes.len() > MAX_PARSED_RULES_PER_SHEET
        || sheet.decls.len() > MAX_HYDRATED_TREE_NODES
        || sheet.kf_stops.len() > MAX_HYDRATED_TREE_NODES
        || sheet.hooks.len() > MAX_HYDRATED_TREE_NODES
        || sheet.theme_defaults.len() > MAX_HYDRATED_TREE_NODES
        || sheet.conditions.len() > MAX_HYDRATED_TREE_NODES
    {
        return Err(bad_static(
            "StaticSheet top-level section exceeds resource cap",
        ));
    }

    let mut budget = HydrateBudget::default();
    let prepared = prepare_static_common(
        sheet.strings,
        sheet.f64s,
        sheet.u32s,
        sheet.calc_nodes,
        sheet.val_nodes,
        sheet.pool_entries,
        sheet.custom_props,
        &mut budget,
    )?;

    for &decl in sheet.decls {
        validate_static_decl(decl, &prepared)?;
    }

    let (sels, sel_sizes, sel_bytes) =
        hydrate_selectors(sheet.strings, sheet.u32s, sheet.sel_nodes, &mut budget)?;
    let (medias, media_sizes, media_bytes) = hydrate_media_nodes(
        sheet.strings,
        sheet.u32s,
        &prepared.vals,
        &prepared.val_sizes,
        &prepared.val_bytes,
        sheet.media_nodes,
        &mut budget,
    )?;
    let (containers, container_sizes, container_bytes) = hydrate_container_nodes(
        sheet.strings,
        sheet.u32s,
        &prepared.vals,
        &prepared.val_sizes,
        &prepared.val_bytes,
        sheet.container_nodes,
        &mut budget,
    )?;
    let (syntaxes, syntax_sizes, syntax_bytes) =
        hydrate_syntax_nodes(sheet.strings, sheet.u32s, sheet.syntax_nodes, &mut budget)?;

    budget.charge_bytes(
        sheet
            .conditions
            .len()
            .saturating_mul(std::mem::size_of::<Arc<RuleCondition>>()),
    )?;
    let mut cond_arcs: Vec<Arc<RuleCondition>> = Vec::with_capacity(sheet.conditions.len());
    for &c in sheet.conditions {
        let rc = match c {
            StaticCond::Media(mi) => {
                let idx = mi as usize;
                let Some(HydratedMedia::List(list)) = medias.get(idx) else {
                    return Err(bad_static("invalid media condition index in StaticSheet"));
                };
                budget.charge_nodes(media_sizes[idx])?;
                budget.charge_bytes(
                    media_bytes[idx].saturating_add(std::mem::size_of::<RuleCondition>()),
                )?;
                RuleCondition::Media(list.clone())
            }
            StaticCond::Container(ci) => {
                let idx = ci as usize;
                let Some(HydratedContainer::Query(q)) = containers.get(idx) else {
                    return Err(bad_static("invalid container query index in StaticSheet"));
                };
                budget.charge_nodes(container_sizes[idx])?;
                budget.charge_bytes(
                    container_bytes[idx].saturating_add(std::mem::size_of::<RuleCondition>()),
                )?;
                RuleCondition::Container(ContainerQueryList {
                    queries: vec![q.clone()],
                })
            }
            StaticCond::StartingStyle => {
                budget.charge_nodes(1)?;
                budget.charge_bytes(std::mem::size_of::<RuleCondition>())?;
                RuleCondition::StartingStyle
            }
        };
        check_rule_condition(&rc)?;
        cond_arcs.push(Arc::new(rc));
    }

    // 预统计实际被引用的 custom_props 与 pool_entries 引用计数（饱和至 2），供 `StaticCurrentMemo` 按需缓存有界序列化；
    // 同时以即将消耗节点数的严格下界预检 `MAX_HYDRATED_TREE_NODES` 与关键帧上限，阻断重叠切片 O(N^2)/O(N^3) CPU DoS。
    budget.charge_bytes(
        prepared
            .custom_names
            .len()
            .saturating_add(prepared.pool_entries.len()),
    )?;
    let mut used_custom = vec![false; prepared.custom_names.len()];
    let mut used_pool = vec![0u8; prepared.pool_entries.len()];
    let mut prescan_nodes = 0usize;
    for rule in sheet.rules {
        let ds = rule.decl_start as usize;
        let de = ds
            .checked_add(rule.decl_len as usize)
            .ok_or_else(|| bad_static("decl slice overflow"))?;
        let slice = sheet
            .decls
            .get(ds..de)
            .ok_or_else(|| bad_static("decl slice out of bounds"))?;
        prescan_nodes = prescan_nodes
            .checked_add(slice.len().max(1))
            .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
        budget.preview_nodes_fit(prescan_nodes)?;
        for &sd in slice {
            mark_decl_refs(sd, &mut used_custom, &mut used_pool);
        }
    }
    for prop in sheet.properties {
        let cidx = prop.custom_idx as usize;
        let slot = used_custom
            .get_mut(cidx)
            .ok_or_else(|| bad_static("property custom_idx out of bounds"))?;
        *slot = true;
    }
    for kf in sheet.keyframes {
        let s = kf.stop_start as usize;
        let e = s
            .checked_add(kf.stop_len as usize)
            .ok_or_else(|| bad_static("keyframe stop slice overflow"))?;
        let stops_ir = sheet
            .kf_stops
            .get(s..e)
            .ok_or_else(|| bad_static("keyframe stop slice out of bounds"))?;
        if stops_ir.len() > MAX_KEYFRAME_STOPS {
            return Err(bad_static(
                "@keyframes exceeds MAX_KEYFRAME_STOPS in StaticSheet",
            ));
        }
        prescan_nodes = prescan_nodes
            .checked_add(stops_ir.len().max(1))
            .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
        budget.preview_nodes_fit(prescan_nodes)?;
        let mut total_kf_decls = 0usize;
        for st in stops_ir {
            let ds = st.decl_start as usize;
            let de = ds
                .checked_add(st.decl_len as usize)
                .ok_or_else(|| bad_static("decl slice overflow"))?;
            let slice = sheet
                .decls
                .get(ds..de)
                .ok_or_else(|| bad_static("decl slice out of bounds"))?;
            total_kf_decls = total_kf_decls.saturating_add(slice.len());
            if total_kf_decls > MAX_KEYFRAME_DECLS_PER_RULE {
                return Err(bad_static(
                    "@keyframes exceeds MAX_KEYFRAME_DECLS_PER_RULE in StaticSheet",
                ));
            }
            prescan_nodes = prescan_nodes
                .checked_add(slice.len())
                .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
            budget.preview_nodes_fit(prescan_nodes)?;
            for &sd in slice {
                mark_decl_refs(sd, &mut used_custom, &mut used_pool);
            }
        }
    }
    for td in sheet.theme_defaults {
        let cidx = td.custom_idx as usize;
        let slot = used_custom
            .get_mut(cidx)
            .ok_or_else(|| bad_static("theme default custom_idx out of bounds"))?;
        *slot = true;
    }
    if used_custom.iter().any(|&u| !u) || used_pool.contains(&0) {
        return Err(bad_static(
            "unreferenced custom property or pool entry in StaticSheet",
        ));
    }

    // Phase 1: 单源选择器/条件/属性门禁 + 有界后代过滤器 + 有界关系复合暂存
    let mut current_memo = StaticCurrentMemo::new(&mut budget, sheet.pool_entries.len())?;
    let mut staged_relations = StagedRelationCompounds::default();
    budget.charge_bytes(
        sheet
            .rules
            .len()
            .saturating_mul(std::mem::size_of::<CompiledRule>()),
    )?;
    let mut staged_rules = Vec::with_capacity(sheet.rules.len());
    for rule in sheet.rules {
        let sel_idx = rule.sel_list as usize;
        let Some(HydratedSel::List(selector)) = sels.get(sel_idx) else {
            return Err(bad_static("invalid rule selector index in StaticSheet"));
        };
        let cs = rule.cond_start as usize;
        let ce = cs
            .checked_add(rule.cond_len as usize)
            .ok_or_else(|| bad_static("condition slice overflow"))?;
        let cond_slice = cond_arcs
            .get(cs..ce)
            .ok_or_else(|| bad_static("condition slice out of bounds"))?;
        let ds = rule.decl_start as usize;
        let de = ds + rule.decl_len as usize;
        let label_str = opt_str_at(sheet.strings, rule.label)?;
        let rule_bytes = sel_bytes[sel_idx]
            .saturating_add(
                cond_slice
                    .len()
                    .saturating_mul(std::mem::size_of::<Arc<RuleCondition>>()),
            )
            .saturating_add((de - ds).saturating_mul(std::mem::size_of::<Decl>()))
            .saturating_add(label_str.map_or(0, str::len));
        budget.charge_nodes(
            sel_sizes[sel_idx]
                .saturating_add(cond_slice.len())
                .saturating_add(de - ds)
                .max(1),
        )?;
        budget.charge_bytes(rule_bytes)?;
        let conds: Arc<[Arc<RuleCondition>]> = Arc::from(cond_slice);
        let label = label_str.map(str::to_owned);
        let (targets_descendants, descendant_filter) = if rule.match_subject_directly {
            if !conds.is_empty() || label.is_some() || !is_canonical_scope_selector(selector) {
                return Err(bad_static(
                    "match_subject_directly requires unconditional `:scope` selector in StaticSheet",
                ));
            }
            (false, None)
        } else {
            check_selector_list_with_mode(CapabilityMatrix::CURRENT, selector, mode)?;
            build_rule_descendant_filter_budgeted(selector, label.as_deref(), &mut |b| {
                budget.charge_bytes(b)
            })?
        };
        let target_ctx =
            RuleTargetContext::from_rule(&conds, selector, rule.match_subject_directly);
        for &sd in &sheet.decls[ds..de] {
            current_memo.check_decl(&mut budget, sd, target_ctx, &prepared, &used_pool)?;
        }
        let prepared_plan = staged_relations.stage_rule_budgeted(
            selector,
            &conds,
            rule.match_subject_directly,
            &mut budget,
        )?;
        staged_rules.push((
            selector.clone(),
            conds,
            ds..de,
            label,
            rule.match_subject_directly,
            targets_descendants,
            descendant_filter,
            prepared_plan,
        ));
    }

    budget.charge_bytes(
        sheet
            .properties
            .len()
            .saturating_mul(std::mem::size_of::<CompiledPropertyRule>()),
    )?;
    let mut staged_props = Vec::with_capacity(sheet.properties.len());
    let mut prop_caps = CapabilityFlags::NONE;
    for prop in sheet.properties {
        let cidx = prop.custom_idx as usize;
        let syn_idx = prop.syntax as usize;
        let Some(syn_ref) = syntaxes.get(syn_idx) else {
            return Err(bad_static("property syntax index out of bounds"));
        };
        let initial_raw_ref = opt_str_at(sheet.strings, prop.initial_raw)?;
        let cs = prop.cond_start as usize;
        let ce = cs
            .checked_add(prop.cond_len as usize)
            .ok_or_else(|| bad_static("condition slice overflow"))?;
        let cond_slice = cond_arcs
            .get(cs..ce)
            .ok_or_else(|| bad_static("condition slice out of bounds"))?;
        let prop_bytes = syntax_bytes[syn_idx]
            .saturating_add(initial_raw_ref.map_or(0, str::len))
            .saturating_add(
                cond_slice
                    .len()
                    .saturating_mul(std::mem::size_of::<Arc<RuleCondition>>()),
            );
        budget.charge_nodes(
            syntax_sizes[syn_idx]
                .saturating_add(cond_slice.len())
                .max(1),
        )?;
        budget.charge_bytes(prop_bytes)?;
        if let Some(raw_s) = initial_raw_ref {
            if raw_s.len() > MAX_INTERNED_VALUE_BYTES {
                return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
            }
            budget.check_css_tokenize_transient(raw_s, true, 3)?;
        }
        check_registered_property_parts_for_current(
            prepared.custom_names[cidx],
            syn_ref,
            initial_raw_ref,
        )?;
        prop_caps = prop_caps.union(required_caps_for_property_initial_value(initial_raw_ref));
        staged_props.push((
            prop.custom_idx,
            syn_ref.clone(),
            prop.inherits,
            initial_raw_ref.map(str::to_owned),
            Arc::from(cond_slice),
        ));
    }

    budget.charge_bytes(
        sheet
            .keyframes
            .len()
            .saturating_mul(std::mem::size_of::<KeyframesDef>().saturating_add(32)),
    )?;
    let mut staged_keyframes = Vec::with_capacity(sheet.keyframes.len());
    for kf in sheet.keyframes {
        let name = str_at(sheet.strings, kf.name)?;
        if name.is_empty() || name.len() > MAX_INTERNED_NAME_BYTES {
            return Err(bad_static("invalid @keyframes name in StaticSheet"));
        }
        let s = kf.stop_start as usize;
        let e = s + kf.stop_len as usize;
        let stops_ir = &sheet.kf_stops[s..e];
        if stops_ir.len() > MAX_KEYFRAME_STOPS {
            return Err(bad_static(
                "@keyframes exceeds MAX_KEYFRAME_STOPS in StaticSheet",
            ));
        }
        let cs = kf.cond_start as usize;
        let ce = cs
            .checked_add(kf.cond_len as usize)
            .ok_or_else(|| bad_static("condition slice overflow"))?;
        let cond_slice = cond_arcs
            .get(cs..ce)
            .ok_or_else(|| bad_static("condition slice out of bounds"))?;
        budget.charge_nodes(stops_ir.len().saturating_add(cond_slice.len()).max(1))?;
        budget.charge_bytes(
            name.len()
                .saturating_add(
                    stops_ir
                        .len()
                        .saturating_mul(std::mem::size_of::<KeyframeStopDef>()),
                )
                .saturating_add(
                    cond_slice
                        .len()
                        .saturating_mul(std::mem::size_of::<Arc<RuleCondition>>()),
                ),
        )?;
        let mut total_kf_decls = 0usize;
        let mut stops = Vec::with_capacity(stops_ir.len());
        for st in stops_ir {
            let offs_slice = u32_slice(sheet.u32s, st.off_start, st.off_len)?;
            if offs_slice.is_empty()
                || offs_slice.len() > MAX_KEYFRAME_OFFSETS_PER_STOP
                || offs_slice.iter().any(|&o| o > 1_000_000)
            {
                return Err(bad_static("invalid keyframe stop offsets in StaticSheet"));
            }
            let ds = st.decl_start as usize;
            let de = ds + st.decl_len as usize;
            total_kf_decls = total_kf_decls.saturating_add(de - ds);
            if total_kf_decls > MAX_KEYFRAME_DECLS_PER_RULE {
                return Err(bad_static(
                    "@keyframes exceeds MAX_KEYFRAME_DECLS_PER_RULE in StaticSheet",
                ));
            }
            budget.charge_nodes(offs_slice.len().saturating_add(de - ds))?;
            budget.charge_bytes(
                offs_slice
                    .len()
                    .saturating_mul(std::mem::size_of::<u32>())
                    .saturating_add((de - ds).saturating_mul(std::mem::size_of::<Decl>())),
            )?;
            for &sd in &sheet.decls[ds..de] {
                if sd.important {
                    return Err(bad_static("`!important` is forbidden inside @keyframes"));
                }
                current_memo.check_decl(
                    &mut budget,
                    sd,
                    RuleTargetContext::INLINE,
                    &prepared,
                    &used_pool,
                )?;
            }
            stops.push((offs_slice.to_vec(), ds..de));
        }
        staged_keyframes.push((name.to_owned(), stops, Arc::from(cond_slice)));
    }

    budget.charge_bytes(
        sheet
            .hooks
            .len()
            .saturating_mul(std::mem::size_of::<String>()),
    )?;
    let mut hooks = Vec::with_capacity(sheet.hooks.len());
    for &h in sheet.hooks {
        let hs = str_at(sheet.strings, h)?;
        if hs.is_empty() || hs.len() > MAX_INTERNED_NAME_BYTES {
            return Err(bad_static("invalid hook name in StaticSheet"));
        }
        budget.charge_nodes(1)?;
        budget.charge_bytes(hs.len())?;
        hooks.push(hs.to_owned());
    }

    budget.charge_bytes(
        sheet
            .theme_defaults
            .len()
            .saturating_mul(std::mem::size_of::<(CustomPropId, Arc<str>)>().saturating_add(32))
            .saturating_add(prepared.custom_names.len()),
    )?;
    let mut seen_defaults = vec![false; prepared.custom_names.len()];
    let mut staged_defaults = Vec::with_capacity(sheet.theme_defaults.len());
    let mut defaults_caps = CapabilityFlags::NONE;
    for td in sheet.theme_defaults {
        let cidx = td.custom_idx as usize;
        if seen_defaults[cidx] {
            return Err(bad_static(
                "duplicate custom property in StaticSheet theme_defaults",
            ));
        }
        seen_defaults[cidx] = true;
        let raw = str_at(sheet.strings, td.raw)?;
        if raw.len() > MAX_INTERNED_VALUE_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
        }
        budget.charge_nodes(1)?;
        budget.charge_bytes(raw.len().saturating_add(24))?;
        budget.check_css_tokenize_transient(raw, false, 1)?;
        check_custom_decl_raw_for_current(prepared.custom_names[cidx], Some(raw))?;
        defaults_caps = defaults_caps.union(required_caps_for_theme_default(raw));
        staged_defaults.push((td.custom_idx, Arc::<str>::from(raw)));
    }

    // 预检 required_caps（在任何全局池写入前执行，确保伪造 required_caps 零污染全局池）
    let mut caps_cache = StaticPoolCapsCache::new(&mut budget, sheet.pool_entries.len())?;
    let mut actual_caps = if staged_keyframes.is_empty() {
        CapabilityFlags::NONE
    } else {
        CapabilityFlags::MOTION
    }
    .union(prop_caps)
    .union(defaults_caps);
    for (_, _, dr, _, _, _, _, _) in &staged_rules {
        for &sd in &sheet.decls[dr.clone()] {
            actual_caps = actual_caps.union(required_caps_for_static_decl(
                sd,
                sheet.pool_entries,
                &prepared.vals,
                &mut caps_cache,
            ));
        }
    }
    for (_, stops, _) in &staged_keyframes {
        for (_, dr) in stops {
            for &sd in &sheet.decls[dr.clone()] {
                actual_caps = actual_caps.union(required_caps_for_static_decl(
                    sd,
                    sheet.pool_entries,
                    &prepared.vals,
                    &mut caps_cache,
                ));
            }
        }
    }
    if sheet.required_caps != actual_caps.bits() {
        return Err(bad_static(
            "StaticSheet required_caps does not match typed AST capabilities",
        ));
    }

    // Phase 2: 固定锁序原子提交 `PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`
    let (custom_ids, pool_ids, compound_ids) = Decl::commit_decoded_blob_tables(
        &prepared.custom_names,
        prepared.pool_entries,
        staged_relations.as_slice(),
    )?;

    let mut rules = Vec::with_capacity(staged_rules.len());
    for (
        selector,
        conditions,
        decl_range,
        label,
        match_subject_directly,
        targets_descendants,
        descendant_filter,
        prep_plan,
    ) in staged_rules
    {
        let decls: Arc<[Decl]> = sheet.decls[decl_range]
            .iter()
            .map(|&d| materialize_decl(d, &custom_ids, &pool_ids))
            .collect();
        let plan = prep_plan.commit(&compound_ids, staged_relations.as_slice());
        rules.push(CompiledRule {
            selector,
            conditions,
            decls,
            rule_order: 0,
            layer: None,
            label,
            match_subject_directly,
            targets_descendants,
            descendant_filter,
            plan,
        });
    }
    let meta = finalize_compiled_rules_with_precomputed_filters(&mut rules);

    let mut properties = Vec::with_capacity(staged_props.len());
    for (cidx, syntax, inherits, initial_value, conditions) in staged_props {
        properties.push(CompiledPropertyRule {
            prop: RegisteredProperty {
                name: custom_ids[cidx as usize],
                syntax,
                inherits,
                initial_value,
            },
            conditions,
            layer: None,
        });
    }

    let mut keyframes = Vec::with_capacity(staged_keyframes.len());
    let mut keyframe_conditions = Vec::with_capacity(staged_keyframes.len());
    let mut keyframe_layers = Vec::with_capacity(staged_keyframes.len());
    for (name, stops, conds) in staged_keyframes {
        let mut kf_stops = Vec::with_capacity(stops.len());
        for (offsets_bp, dr) in stops {
            let decls: Arc<[Decl]> = sheet.decls[dr]
                .iter()
                .map(|&d| materialize_decl(d, &custom_ids, &pool_ids))
                .collect();
            kf_stops.push(KeyframeStopDef { offsets_bp, decls });
        }
        keyframes.push(KeyframesDef {
            name,
            stops: kf_stops,
        });
        keyframe_conditions.push(conds);
        keyframe_layers.push(None);
    }

    let theme_defaults = super::sort_util::sort_and_dedup_theme_defaults(
        staged_defaults
            .into_iter()
            .map(|(cidx, raw)| (custom_ids[cidx as usize], raw))
            .collect(),
    );

    let (self_vp, desc_vp) =
        extract_sheet_viewport_media_deps(&rules, &properties, &keyframe_conditions, &[]);

    Ok(CompiledSheet {
        data: Arc::new(CompiledSheetData {
            identity_id: next_sheet_identity_id(),
            rules,
            properties,
            keyframes,
            keyframe_conditions,
            keyframe_layers,
            hooks,
            layer_order: Vec::new(),
            checked_current: true,
            required_caps: actual_caps,
            theme_defaults,
            deps: meta.deps,
            targets_descendants: meta.targets_descendants,
            descendant_has_container_queries: meta.descendant_has_container_queries,
            pseudo_element_mask: meta.pseudo_element_mask,
            descendant_pseudo_element_mask: meta.descendant_pseudo_element_mask,
            self_viewport_media: self_vp,
            descendant_viewport_media: desc_vp,
        }),
    })
}

/// 将类型化静态内联声明 [`StaticInlineDecls`] 水合为 `Vec<InlineDecl>`（两阶段原子提交）。
pub(crate) fn hydrate_static_inline_decls(
    inline: &StaticInlineDecls,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    hydrate_static_inline_view(&inline.as_view())
}

pub(super) fn hydrate_static_inline_view(
    inline: &StaticInlineView<'_>,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    if (inline.required_caps & !CapabilityFlags::ALL_KNOWN_MASK) != 0 {
        return Err(bad_static(
            "unknown capability flag bits in StaticInlineDecls",
        ));
    }
    if inline.decls.len() > MAX_HYDRATED_TREE_NODES {
        return Err(bad_static("StaticInlineDecls decl count exceeds budget"));
    }
    let mut budget = HydrateBudget::default();
    let prepared = prepare_static_common(
        inline.strings,
        inline.f64s,
        inline.u32s,
        inline.calc_nodes,
        inline.val_nodes,
        inline.pool_entries,
        inline.custom_props,
        &mut budget,
    )?;

    budget.charge_bytes(
        inline
            .decls
            .len()
            .saturating_mul(std::mem::size_of::<InlineDecl>()),
    )?;
    let mut used_custom = vec![false; prepared.custom_names.len()];
    let mut used_pool = vec![0u8; prepared.pool_entries.len()];
    for &sd in inline.decls {
        budget.charge_nodes(1)?;
        validate_static_decl(sd, &prepared)?;
        mark_decl_refs(sd, &mut used_custom, &mut used_pool);
    }
    if used_custom.iter().any(|&u| !u) || used_pool.contains(&0) {
        return Err(bad_static(
            "unreferenced custom property or pool entry in StaticInlineDecls",
        ));
    }

    let mut current_memo = StaticCurrentMemo::new(&mut budget, inline.pool_entries.len())?;
    let mut caps_cache = StaticPoolCapsCache::new(&mut budget, inline.pool_entries.len())?;
    let mut actual_caps = CapabilityFlags::NONE;
    for &sd in inline.decls {
        current_memo.check_decl(
            &mut budget,
            sd,
            RuleTargetContext::INLINE,
            &prepared,
            &used_pool,
        )?;
        actual_caps = actual_caps.union(required_caps_for_static_decl(
            sd,
            inline.pool_entries,
            &prepared.vals,
            &mut caps_cache,
        ));
    }
    if inline.required_caps != actual_caps.bits() {
        return Err(bad_static(
            "StaticInlineDecls required_caps does not match typed AST capabilities",
        ));
    }

    let (custom_ids, pool_ids, _) =
        Decl::commit_decoded_blob_tables(&prepared.custom_names, prepared.pool_entries, &[])?;

    Ok(inline
        .decls
        .iter()
        .map(|&d| {
            InlineDecl::from_checked_current_decl(materialize_decl(d, &custom_ids, &pool_ids))
        })
        .collect())
}
