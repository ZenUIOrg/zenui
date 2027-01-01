//! 类型化静态级联 IR（`ZCT1`）零解析 O(N) 迭代水合器。
//!
//! 复用于静态编译生成的 [`StaticSheet`] / [`StaticInlineDecls`] 以及编译期自检的拥有所有权视图：
//! - 全程零 `zenui-css-value-parse` 调用、零调用栈递归；
//! - 显式执行后序无环校验、DAG 展开节点总量与嵌套深度预算、[`standard_property_status`] `CURRENT` 白名单、
//!   单源 [`check_selector_list_with_mode`] 选择器门禁与 O(N+M) 缓存式 `required_caps` 复算；
//! - Phase 2 复用固定锁序三池原子提交（`PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`），
//!   任一失败保证全局池零写入。

use std::collections::HashSet;
use std::sync::Arc;

use zenui_css_ir::at_rule::ContainerQueryList;
use zenui_css_ir::parser::RuleCondition;
use zenui_css_ir::selector::{PseudoClass, SelectorList, SimpleSelector};
use zenui_css_ir::value::{CssValue, named_color_by_index};

use super::InlineDecl;
use super::capability::{CapabilityMatrix, RuleTargetContext, SelectorCheckMode};
use super::capability_conditions::check_rule_condition;
use super::capability_props::standard_property_status;
use super::capability_resolve::{
    check_custom_decl_raw_for_current, check_standard_decl_parts_for_current,
};
use super::capability_selectors::check_selector_list_with_mode;
use super::caps::{
    CapPredicate, CapabilityFlags, css_value_contains_dashed_border_style,
    css_value_contains_gradient, css_value_contains_grid_display, required_caps_for_decl,
    required_caps_for_property_initial_value_ast, required_caps_for_standard_with,
};
use super::deps::StagedRelationCompounds;
use super::property::{CustomPropId, MAX_INTERNED_NAME_BYTES, PropertyId};
use super::sheet::{
    CompiledPropertyRule, CompiledRule, CompiledSheet, CompiledSheetData, KeyframeStopDef,
    KeyframesDef, RegisteredProperty, SheetParseError, next_sheet_identity_id,
};
use super::sheet_descendant::finalize_compiled_rules;
use super::static_ir::{
    NONE_U32, StaticCalc, StaticCond, StaticContainerNode, StaticDecl, StaticDeclVal,
    StaticInlineDecls, StaticKeyframe, StaticKfStop, StaticMediaNode, StaticPoolEntry,
    StaticPropId, StaticPropRule, StaticRule, StaticSelNode, StaticSheet, StaticSyntaxNode,
    StaticThemeDefault, StaticVal,
};
use super::static_ir_hydrate_nodes::{
    HydratedContainer, HydratedMedia, HydratedSel, bad_static, charge_tree_nodes,
    hydrate_container_nodes, hydrate_media_nodes, hydrate_selectors, hydrate_syntax_nodes,
    hydrate_values_and_calcs, opt_str_at, str_at, u32_slice,
};
use super::value::{
    CompactColor, Decl, DeclInternError, F32Bits, MAX_INTERNED_VALUE_BYTES, NamedColorId,
    StagedBlobPoolEntry, Value, css_value_contains_attr,
};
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
    Other,
}

struct PreparedStaticTables<'a> {
    custom_names: Vec<&'a str>,
    pool_entries: Vec<StagedBlobPoolEntry>,
    pool_is_custom: Vec<bool>,
    pool_has_raw_tokens: Vec<bool>,
    pool_val_kind: Vec<PoolValKind>,
    pool_val_idx: Vec<usize>,
    pool_raw_str: Vec<Option<&'a str>>,
    pool_author_str: Vec<Option<&'a str>>,
    vals: Vec<CssValue>,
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
    budget: &mut usize,
) -> Result<PreparedStaticTables<'a>, SheetParseError> {
    let mut custom_names = Vec::with_capacity(custom_props_ir.len());
    for &sidx in custom_props_ir {
        let name = str_at(strings, sidx)?;
        if !PropertyId::is_valid_custom_name(name) || name.len() > MAX_INTERNED_NAME_BYTES {
            return Err(bad_static("invalid custom property name in static IR"));
        }
        custom_names.push(name);
    }
    let super::static_ir_hydrate_nodes::HydratedValues {
        vals,
        sizes: val_sizes,
        has_raw: val_has_raw,
    } = hydrate_values_and_calcs(strings, f64s, u32s, calc_nodes, val_nodes, budget)?;
    let mut pool_entries = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_is_custom = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_has_raw_tokens = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_val_kind = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_val_idx = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_raw_str = Vec::with_capacity(pool_entries_ir.len());
    let mut pool_author_str = Vec::with_capacity(pool_entries_ir.len());
    for &entry in pool_entries_ir {
        match entry {
            StaticPoolEntry::Css { val, raw } => {
                let vi = val as usize;
                let css_val = vals
                    .get(vi)
                    .cloned()
                    .ok_or_else(|| bad_static("pool val index out of bounds in static IR"))?;
                charge_tree_nodes(budget, val_sizes[vi])?;
                let kind = match css_val {
                    CssValue::Ident(_) => PoolValKind::Ident,
                    CssValue::Var { .. } => PoolValKind::Var,
                    CssValue::Calc(_) => PoolValKind::Calc,
                    _ => PoolValKind::Other,
                };
                let raw_opt = opt_str_at(strings, raw)?;
                if raw_opt.is_some_and(|r| r.len() > MAX_INTERNED_VALUE_BYTES) {
                    return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                }
                pool_entries.push(StagedBlobPoolEntry::prepare_css(css_val, raw_opt)?);
                pool_is_custom.push(false);
                pool_has_raw_tokens.push(val_has_raw[vi]);
                pool_val_kind.push(kind);
                pool_val_idx.push(vi);
                pool_raw_str.push(raw_opt);
                pool_author_str.push(None);
            }
            StaticPoolEntry::Custom { val, raw, author } => {
                let vi = val as usize;
                let css_val = vals
                    .get(vi)
                    .cloned()
                    .ok_or_else(|| bad_static("custom pool val index out of bounds"))?;
                charge_tree_nodes(budget, val_sizes[vi])?;
                let raw_s = str_at(strings, raw)?;
                let author_s = str_at(strings, author)?;
                pool_entries.push(StagedBlobPoolEntry::prepare_custom(
                    css_val, raw_s, author_s,
                )?);
                pool_is_custom.push(true);
                pool_has_raw_tokens.push(val_has_raw[vi]);
                pool_val_kind.push(PoolValKind::Other);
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
        pool_has_raw_tokens,
        pool_val_kind,
        pool_val_idx,
        pool_raw_str,
        pool_author_str,
        vals,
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
                StaticDeclVal::Empty | StaticDeclVal::Wide(_) | StaticDeclVal::CurrentColor => {}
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
                    if prepared.pool_has_raw_tokens[idx] {
                        return Err(bad_static("RawTokens rejected on standard property"));
                    }
                    let kind = prepared.pool_val_kind[idx];
                    let tag_ok = match decl.val {
                        StaticDeclVal::Ident(_) => kind == PoolValKind::Ident,
                        StaticDeclVal::Var(_) => kind == PoolValKind::Var,
                        StaticDeclVal::Calc(_) => kind == PoolValKind::Calc,
                        StaticDeclVal::Complex(_) => true,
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

/// 单源 ADR-0086 Tier-A（`CURRENT`）声明校验（按 `(pool_idx, prop, target_ctx)` 记忆化，严格 O(N + M)）。
struct StaticCurrentMemo {
    std_checked: HashSet<(u32, super::property::StandardProperty, u8)>,
    custom_checked: Vec<bool>,
}

impl StaticCurrentMemo {
    fn new(pool_len: usize) -> Self {
        Self {
            std_checked: HashSet::new(),
            custom_checked: vec![false; pool_len],
        }
    }

    fn check_decl(
        &mut self,
        sd: StaticDecl,
        target_ctx: RuleTargetContext,
        prepared: &PreparedStaticTables<'_>,
    ) -> Result<(), SheetParseError> {
        match sd.prop {
            StaticPropId::Custom(cidx) => {
                if let StaticDeclVal::CustomRaw(pi) = sd.val {
                    let idx = pi as usize;
                    if !self.custom_checked[idx] {
                        let name = prepared.custom_names[cidx as usize];
                        let raw = prepared.pool_raw_str[idx];
                        let author = prepared.pool_author_str[idx];
                        check_custom_decl_raw_for_current(name, raw)?;
                        if author != raw {
                            check_custom_decl_raw_for_current(name, author)?;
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
                    if self.std_checked.insert(key) {
                        let idx = pi as usize;
                        let css_val = &prepared.vals[prepared.pool_val_idx[idx]];
                        let raw_opt = prepared.pool_raw_str[idx];
                        check_standard_decl_parts_for_current(
                            std_prop, css_val, raw_opt, target_ctx,
                        )?;
                    }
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
    fn new(pool_len: usize) -> Self {
        Self {
            bits: vec![0u8; pool_len],
        }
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

/// 将类型化静态样式表 [`StaticSheet`] 水合为 [`CompiledSheet`]（两阶段原子提交，零解析）。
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
    let mut budget = 0usize;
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

    let sels = hydrate_selectors(sheet.strings, sheet.u32s, sheet.sel_nodes, &mut budget)?;
    let medias = hydrate_media_nodes(
        sheet.strings,
        sheet.u32s,
        &prepared.vals,
        sheet.media_nodes,
        &mut budget,
    )?;
    let containers = hydrate_container_nodes(
        sheet.strings,
        sheet.u32s,
        &prepared.vals,
        sheet.container_nodes,
        &mut budget,
    )?;
    let syntaxes =
        hydrate_syntax_nodes(sheet.strings, sheet.u32s, sheet.syntax_nodes, &mut budget)?;

    let mut cond_arcs: Vec<Arc<RuleCondition>> = Vec::with_capacity(sheet.conditions.len());
    for &c in sheet.conditions {
        let rc = match c {
            StaticCond::Media(mi) => {
                let Some(HydratedMedia::List(list)) = medias.get(mi as usize) else {
                    return Err(bad_static("invalid media condition index in StaticSheet"));
                };
                RuleCondition::Media(list.clone())
            }
            StaticCond::Container(ci) => {
                let Some(HydratedContainer::Query(q)) = containers.get(ci as usize) else {
                    return Err(bad_static("invalid container query index in StaticSheet"));
                };
                RuleCondition::Container(ContainerQueryList {
                    queries: vec![q.clone()],
                })
            }
            StaticCond::StartingStyle => RuleCondition::StartingStyle,
        };
        check_rule_condition(&rc)?;
        cond_arcs.push(Arc::new(rc));
    }

    let slice_conds =
        |start: u32, len: u32| -> Result<Arc<[Arc<RuleCondition>]>, SheetParseError> {
            let s = start as usize;
            let e = s
                .checked_add(len as usize)
                .ok_or_else(|| bad_static("condition slice overflow"))?;
            let slice = cond_arcs
                .get(s..e)
                .ok_or_else(|| bad_static("condition slice out of bounds"))?;
            Ok(Arc::from(slice))
        };

    let slice_decl_indices =
        |start: u32, len: u32| -> Result<std::ops::Range<usize>, SheetParseError> {
            let s = start as usize;
            let e = s
                .checked_add(len as usize)
                .ok_or_else(|| bad_static("decl slice overflow"))?;
            if e > sheet.decls.len() {
                return Err(bad_static("decl slice out of bounds"));
            }
            Ok(s..e)
        };

    // Phase 1: 单源选择器/条件/属性门禁 + 关系复合暂存 + 规则/@property/@keyframes/theme_defaults 预检
    let mut current_memo = StaticCurrentMemo::new(sheet.pool_entries.len());
    let mut staged_relations = StagedRelationCompounds::default();
    let mut staged_rules = Vec::with_capacity(sheet.rules.len());
    for rule in sheet.rules {
        let Some(HydratedSel::List(selector)) = sels.get(rule.sel_list as usize) else {
            return Err(bad_static("invalid rule selector index in StaticSheet"));
        };
        let conds = slice_conds(rule.cond_start, rule.cond_len)?;
        let decl_range = slice_decl_indices(rule.decl_start, rule.decl_len)?;
        let label = opt_str_at(sheet.strings, rule.label)?.map(str::to_owned);
        if rule.match_subject_directly {
            if !conds.is_empty() || label.is_some() || !is_canonical_scope_selector(selector) {
                return Err(bad_static(
                    "match_subject_directly requires unconditional `:scope` selector in StaticSheet",
                ));
            }
        } else {
            check_selector_list_with_mode(CapabilityMatrix::CURRENT, selector, mode)?;
        }
        let target_ctx =
            RuleTargetContext::from_rule(&conds, selector, rule.match_subject_directly);
        for &sd in &sheet.decls[decl_range.clone()] {
            current_memo.check_decl(sd, target_ctx, &prepared)?;
        }
        let prepared_plan =
            staged_relations.stage_rule(selector, &conds, rule.match_subject_directly)?;
        staged_rules.push((
            selector.clone(),
            conds,
            decl_range,
            label,
            rule.match_subject_directly,
            prepared_plan,
        ));
    }

    let mut staged_props = Vec::with_capacity(sheet.properties.len());
    for prop in sheet.properties {
        if (prop.custom_idx as usize) >= prepared.custom_names.len() {
            return Err(bad_static("property custom_idx out of bounds"));
        }
        let syntax = syntaxes
            .get(prop.syntax as usize)
            .cloned()
            .ok_or_else(|| bad_static("property syntax index out of bounds"))?;
        let initial_raw = opt_str_at(sheet.strings, prop.initial_raw)?.map(str::to_owned);
        if initial_raw
            .as_deref()
            .is_some_and(|v| v.len() > MAX_INTERNED_VALUE_BYTES)
        {
            return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
        }
        if syntax != super::sheet::PropertySyntax::Universal && initial_raw.is_none() {
            return Err(bad_static(
                "non-universal @property requires initial-value in StaticSheet",
            ));
        }
        let initial_val = if prop.initial_val == NONE_U32 {
            None
        } else {
            Some(
                prepared
                    .vals
                    .get(prop.initial_val as usize)
                    .cloned()
                    .ok_or_else(|| bad_static("property initial_val out of bounds"))?,
            )
        };
        let conds = slice_conds(prop.cond_start, prop.cond_len)?;
        staged_props.push((
            prop.custom_idx,
            syntax,
            prop.inherits,
            initial_raw,
            initial_val,
            conds,
        ));
    }

    let mut staged_keyframes = Vec::with_capacity(sheet.keyframes.len());
    for kf in sheet.keyframes {
        let name = str_at(sheet.strings, kf.name)?.to_owned();
        let s = kf.stop_start as usize;
        let e = s
            .checked_add(kf.stop_len as usize)
            .ok_or_else(|| bad_static("keyframe stop slice overflow"))?;
        let stops_ir = sheet
            .kf_stops
            .get(s..e)
            .ok_or_else(|| bad_static("keyframe stop slice out of bounds"))?;
        let mut stops = Vec::with_capacity(stops_ir.len());
        for st in stops_ir {
            let offs = u32_slice(sheet.u32s, st.off_start, st.off_len)?.to_vec();
            if offs.is_empty() || offs.iter().any(|&o| o > 1_000_000) {
                return Err(bad_static("invalid keyframe stop offsets in StaticSheet"));
            }
            let dr = slice_decl_indices(st.decl_start, st.decl_len)?;
            for &sd in &sheet.decls[dr.clone()] {
                current_memo.check_decl(sd, RuleTargetContext::INLINE, &prepared)?;
            }
            stops.push((offs, dr));
        }
        let conds = slice_conds(kf.cond_start, kf.cond_len)?;
        staged_keyframes.push((name, stops, conds));
    }

    let mut hooks = Vec::with_capacity(sheet.hooks.len());
    for &h in sheet.hooks {
        hooks.push(str_at(sheet.strings, h)?.to_owned());
    }

    let mut staged_defaults = Vec::with_capacity(sheet.theme_defaults.len());
    for td in sheet.theme_defaults {
        if (td.custom_idx as usize) >= prepared.custom_names.len() {
            return Err(bad_static("theme default custom_idx out of bounds"));
        }
        let raw = str_at(sheet.strings, td.raw)?;
        let typed_val = if td.val == NONE_U32 {
            None
        } else {
            Some(
                prepared
                    .vals
                    .get(td.val as usize)
                    .cloned()
                    .ok_or_else(|| bad_static("theme default val index out of bounds"))?,
            )
        };
        staged_defaults.push((td.custom_idx, Arc::<str>::from(raw), typed_val));
    }

    // 预检 required_caps（在任何全局池写入前执行，确保伪造 required_caps 零污染全局池）
    let mut caps_cache = StaticPoolCapsCache::new(sheet.pool_entries.len());
    let mut actual_caps = if staged_keyframes.is_empty() {
        CapabilityFlags::NONE
    } else {
        CapabilityFlags::MOTION
    };
    for (_, _, dr, _, _, _) in &staged_rules {
        for &sd in &sheet.decls[dr.clone()] {
            actual_caps = actual_caps.union(required_caps_for_static_decl(
                sd,
                sheet.pool_entries,
                &prepared.vals,
                &mut caps_cache,
            ));
        }
    }
    for (_, _, _, _, init_val, _) in &staged_props {
        actual_caps = actual_caps.union(required_caps_for_property_initial_value_ast(
            init_val.as_ref(),
        ));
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
    for (selector, conditions, decl_range, label, match_subject_directly, prep_plan) in staged_rules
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
            targets_descendants: false,
            descendant_filter: None,
            plan,
        });
    }
    let meta = finalize_compiled_rules(&mut rules);

    let mut properties = Vec::with_capacity(staged_props.len());
    for (cidx, syntax, inherits, initial_value, initial_value_ast, conditions) in staged_props {
        properties.push(CompiledPropertyRule {
            prop: RegisteredProperty {
                name: custom_ids[cidx as usize],
                syntax,
                inherits,
                initial_value,
            },
            initial_value_ast: initial_value_ast.map(Arc::new),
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

    // 同步排序去重 `theme_defaults` 与 `theme_defaults_ast`（同 ID 后项覆盖前项）。
    let mut indexed_defaults: Vec<(CustomPropId, usize, Arc<str>, Option<CssValue>)> =
        staged_defaults
            .into_iter()
            .enumerate()
            .map(|(ord, (cidx, raw, ast))| (custom_ids[cidx as usize], ord, raw, ast))
            .collect();
    indexed_defaults.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut td_raw: Vec<(CustomPropId, Arc<str>)> = Vec::with_capacity(indexed_defaults.len());
    let mut td_ast: Vec<(CustomPropId, Arc<CssValue>)> = Vec::new();
    for (cid, _, raw, ast) in indexed_defaults {
        if let Some(last) = td_raw.last_mut()
            && last.0 == cid
        {
            last.1 = raw;
            if let Some(last_ast) = td_ast.last_mut()
                && last_ast.0 == cid
            {
                if let Some(v) = ast {
                    last_ast.1 = Arc::new(v);
                } else {
                    td_ast.pop();
                }
            } else if let Some(v) = ast {
                td_ast.push((cid, Arc::new(v)));
            }
        } else {
            td_raw.push((cid, raw));
            if let Some(v) = ast {
                td_ast.push((cid, Arc::new(v)));
            }
        }
    }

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
            theme_defaults: Arc::from(td_raw),
            theme_defaults_ast: Arc::from(td_ast),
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

/// 将类型化静态内联声明 [`StaticInlineDecls`] 水合为 `Vec<InlineDecl>`（两阶段原子提交，零解析）。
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
    let mut budget = 0usize;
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

    let mut current_memo = StaticCurrentMemo::new(inline.pool_entries.len());
    let mut caps_cache = StaticPoolCapsCache::new(inline.pool_entries.len());
    let mut actual_caps = CapabilityFlags::NONE;
    for &sd in inline.decls {
        validate_static_decl(sd, &prepared)?;
        current_memo.check_decl(sd, RuleTargetContext::INLINE, &prepared)?;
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
