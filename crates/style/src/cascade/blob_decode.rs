//! 编译期样式表（`ZCS1`）与内联声明（`ZCI1`）零解析二进制解码与两阶段原子水合器。
//!
//! - **Phase 1（零全局锁）**：严格校验魔数、ABI 指纹、UTF-8、数组索引、有限浮点数、嵌套深度、
//!   累计解码字节预算、表项全引用性、`:scope` 直接匹配不变量与 `CapabilityMatrix::CURRENT`
//!   单源能力核验，同时通过 [`StagedRelationCompounds`] 单源重建关系复合表；
//! - **Phase 2（单次三池原子提交）**：严格按固定锁序（`PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`）
//!   预检三池剩余容量并一次性提交，再调用 `finalize_compiled_rules` 与
//!   `extract_sheet_viewport_media_deps` 单源重建全部派生摘要；任一错误均保证三池零污染。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use zenui_css::at_rule::{
    MAX_KEYFRAME_DECLS_PER_RULE, MAX_PARSED_RULES_PER_SHEET, render_tokens_raw,
};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::parser::{LayerOrderDecl, RuleCondition};
use zenui_css::selector::{PseudoClass, SelectorList, SimpleSelector};
use zenui_css::value::{
    CssValue, ListSeparator, parse_value_tokens, validate_declaration_value_tokens,
};

use super::InlineDecl;
use super::blob_codec::{
    BLOB_ABI_HASH, BlobReader, MAGIC_INLINE, MAGIC_SHEET, MAX_CURRENT_LOWERED_SELECTOR_DEPTH,
    MAX_CURRENT_STRICT_SELECTOR_DEPTH, MAX_FULL_CASCADE_SELECTOR_NESTING_DEPTH, StringTable,
    u8_to_compact_unit, u8_to_sys_color, u8_to_wide_kw,
};
use super::capability::{
    CapabilityMatrix, RuleTargetContext, SelectorCheckMode, layer_unsupported_error,
};
use super::capability_resolve::{
    check_custom_decl_raw_for_current, check_standard_decl_header_for_current,
    check_standard_decl_parts_for_current,
};
use super::deps::{PreparedRuleRelationPlan, StagedRelationCompounds};
use super::property::{
    CustomPropId, InternCapacityError, MAX_INTERNED_NAME_BYTES, MAX_INTERNED_PROPERTIES,
    PropertyId, StandardProperty,
};
use super::property_syntax::{
    check_registered_property_parts_for_current, is_valid_full_cascade_property_parts,
};
use super::sheet::{
    CompiledPropertyRule, CompiledRule, CompiledSheet, CompiledSheetData, KeyframeStopDef,
    KeyframesDef, PropertySyntax, RegisteredProperty, SheetParseError, next_sheet_identity_id,
};
use super::sheet_descendant::{
    DescendantSelectorFilter, build_rule_descendant_filter_budgeted,
    finalize_compiled_rules_with_precomputed_filters,
};
use super::value::{
    CompactColor, Decl, DeclInternError, F32Bits, MAX_INTERNED_VALUE_BYTES, MAX_INTERNED_VALUES,
    NamedColorId, PoolValueTag, StagedBlobPoolEntry, Value, ValuePoolId,
    parse_custom_css_wide_keyword_tokens,
};
use super::value_helpers::{is_integer_sensitive_property, try_serialize_css_value_raw_bounded};
use super::viewport_deps::extract_sheet_viewport_media_deps;

#[path = "blob_decode_ast.rs"]
mod ast;
#[path = "blob_decode_cond.rs"]
mod cond;
#[path = "blob_decode_value.rs"]
mod val;
use ast::{SelectorDecodePolicy, read_selector_list};
use cond::read_conditions;
use val::read_css_value;

#[derive(Clone, Copy)]
enum StagedProp {
    Standard(StandardProperty),
    Custom(usize),
}

#[derive(Clone, Copy)]
enum StagedVal {
    Inline(Value),
    Pool(PoolValueTag, usize),
}

#[derive(Clone, Copy)]
struct StagedDecl {
    prop: StagedProp,
    val: StagedVal,
    important: bool,
}

impl StagedDecl {
    fn resolve(self, custom_ids: &[CustomPropId], pool_ids: &[ValuePoolId]) -> Decl {
        let property = match self.prop {
            StagedProp::Standard(p) => PropertyId::Standard(p),
            StagedProp::Custom(idx) => PropertyId::Custom(custom_ids[idx]),
        };
        let value = match self.val {
            StagedVal::Inline(v) => v,
            StagedVal::Pool(tag, idx) => tag.wrap(pool_ids[idx]),
        };
        Decl::new(property, value, self.important)
    }
}

struct StagedRule {
    match_subject_directly: bool,
    layer: Option<Arc<str>>,
    label: Option<String>,
    selector: SelectorList,
    targets_descendants: bool,
    descendant_filter: Option<Arc<DescendantSelectorFilter>>,
    conditions: Arc<[Arc<RuleCondition>]>,
    decls: Vec<StagedDecl>,
}

struct StagedPropertyRule {
    prop_idx: usize,
    syntax: PropertySyntax,
    inherits: bool,
    initial_value: Option<String>,
    conditions: Arc<[Arc<RuleCondition>]>,
    layer: Option<Arc<str>>,
}

struct StagedKeyframeStop {
    offsets_bp: Vec<u32>,
    decls: Vec<StagedDecl>,
}

struct StagedKeyframes {
    name: String,
    stops: Vec<StagedKeyframeStop>,
    conditions: Arc<[Arc<RuleCondition>]>,
    layer: Option<Arc<str>>,
}

pub(super) fn bad(msg: &'static str) -> SheetParseError {
    SheetParseError::Parse(msg.to_owned())
}

pub(super) fn opt_str_at<'a>(
    strings: &mut StringTable<'a>,
    idx: Option<usize>,
) -> Result<Option<&'a str>, SheetParseError> {
    match idx {
        None => Ok(None),
        Some(i) => Ok(Some(strings.get(i)?)),
    }
}

/// 单次词法化并校验自定义属性原文：
/// 必须至少包含一个非空白记号（允许 `U+00A0` 等非 ASCII 标识符、拒绝 `""`/`"   "`/`"/*c*/"`），
/// 不能为已折叠为内联 `Value::Wide` 的 CSS 全局关键字，且满足 `<declaration-value>` 语法。
fn tokenize_and_validate_custom_raw(raw: &str) -> Result<Vec<SpannedToken>, SheetParseError> {
    let tokens = tokenize(raw)
        .map_err(|_| bad("invalid custom property raw value syntax in compiled style blob"))?;
    if !tokens
        .iter()
        .any(|tok| !matches!(tok.token, CssToken::Whitespace))
    {
        return Err(bad(
            "empty custom property must use inline Value::Empty in compiled style blob",
        ));
    }
    if parse_custom_css_wide_keyword_tokens(&tokens).is_some() {
        return Err(bad(
            "CSS-wide keyword custom property must use inline Value::Wide in compiled style blob",
        ));
    }
    validate_declaration_value_tokens(&tokens, 0, true)
        .map_err(|_| bad("invalid custom property raw value syntax in compiled style blob"))?;
    Ok(tokens)
}

/// 校验已词法化的规范池原文与线载 `CssValue` AST 语义严格一致，防止伪造载荷令
/// `direct_var`/AST 快路径与原文替换路径出现分叉。
fn check_tokens_match_css_value(
    raw: &str,
    tokens: &[SpannedToken],
    value: &CssValue,
    allow_empty_comma_raw_tokens: bool,
) -> Result<(), SheetParseError> {
    let matches = match parse_value_tokens(tokens) {
        Ok(parsed) => {
            parsed == *value
                || (allow_empty_comma_raw_tokens
                    && matches!(
                        (&parsed, value),
                        (
                            CssValue::List {
                                separator: ListSeparator::Comma,
                                items,
                            },
                            CssValue::RawTokens(raw_s),
                        ) if items.iter().any(|i| matches!(i, CssValue::Empty)) && raw_s == raw
                    ))
        }
        Err(_) => matches!(value, CssValue::RawTokens(raw_s) if raw_s == raw),
    };
    if !matches {
        return Err(bad(
            "pooled raw text disagrees with decoded CssValue AST in compiled style blob",
        ));
    }
    Ok(())
}

/// 单次词法化并校验标准属性池项携带的规范原文 `raw` 与线载 `CssValue` AST 完全一致。
fn validate_canonical_css_raw_matches_value(
    raw: &str,
    value: &CssValue,
) -> Result<(), SheetParseError> {
    let tokens = tokenize(raw)
        .map_err(|_| bad("invalid pooled declaration raw text syntax in compiled style blob"))?;
    validate_declaration_value_tokens(&tokens, 0, true)
        .map_err(|_| bad("invalid pooled declaration raw text syntax in compiled style blob"))?;
    if render_tokens_raw(&tokens) != raw {
        return Err(bad(
            "non-canonical pooled declaration raw text in compiled style blob",
        ));
    }
    check_tokens_match_css_value(raw, &tokens, value, true)
}

fn validate_layer_name(name: &str) -> Result<(), SheetParseError> {
    if name.is_empty()
        || name.len() > zenui_css::at_rule::MAX_LAYER_NAME_BYTES.saturating_mul(4)
        || zenui_css::at_rule::layer_name_budget_bytes(name)
            > zenui_css::at_rule::MAX_LAYER_NAME_BYTES
    {
        return Err(bad("invalid `@layer` name in compiled style blob"));
    }
    // 校验所有未转义 `.` 分隔段非空，且 `(anonymous#...)` 内部消歧段符合受控紧凑格式，
    // 防止伪造 `(anonymous#<4 MiB>)` 借 11 字节匿名段预算绕过层名上限。
    let bytes = name.as_bytes();
    let mut seg_start = 0usize;
    let mut i = 0usize;
    let check_seg = |seg: &str| -> Result<(), SheetParseError> {
        if seg.is_empty() {
            return Err(bad("empty `@layer` segment in compiled style blob"));
        }
        if let Some(rest) = seg.strip_prefix("(anonymous#") {
            let Some(body) = rest.strip_suffix(')') else {
                return Err(bad(
                    "invalid anonymous `@layer` segment in compiled style blob",
                ));
            };
            if body.is_empty()
                || body.len() > 64
                || !body
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'b' | b'_' | b'#'))
            {
                return Err(bad(
                    "invalid anonymous `@layer` segment in compiled style blob",
                ));
            }
        }
        Ok(())
    };
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += name[i..].chars().next().map_or(1, char::len_utf8);
            }
            continue;
        }
        if bytes[i] == b'.' {
            check_seg(&name[seg_start..i])?;
            i += 1;
            seg_start = i;
            continue;
        }
        i += 1;
    }
    check_seg(&name[seg_start..])
}

fn is_canonical_scope_selector(list: &SelectorList) -> bool {
    let [complex] = list.selectors.as_slice() else {
        return false;
    };
    complex.tail.is_empty()
        && complex.head.element.is_none()
        && complex.head.pseudo_element.is_none()
        && matches!(
            complex.head.simples.as_slice(),
            [SimpleSelector::PseudoClass(PseudoClass::Scope)]
        )
}

/// 从 `ZCS1` 编译期二进制载荷零解析水合 [`CompiledSheet`]（两阶段事务提交，失败零池污染）。
///
/// 通用往返入口允许解码 `FULL_CASCADE` 载荷（`checked_current = false`）与 Tailwind 下沉载荷；
/// 宏展开的 `CURRENT` 专用入口（[`super::Sheet::scope_compiled_blob`]、
/// [`super::Sheet::interned_compiled_blob`]）会强制要求 `checked_current == true`。
pub fn decode_compiled_sheet(bytes: &[u8]) -> Result<CompiledSheet, SheetParseError> {
    decode_compiled_sheet_with_mode(bytes, SelectorCheckMode::Lowered, false)
}

/// 按指定 [`SelectorCheckMode`] 与 `require_current` 策略从 `ZCS1` 载荷水合 [`CompiledSheet`]。
///
/// - `Sheet::scope_compiled_blob`（作者 `css!`）使用 `(SelectorCheckMode::Strict, true)`；
/// - `Sheet::interned_compiled_blob`（Tailwind 下沉）使用 `(SelectorCheckMode::Lowered, true)`。
pub(crate) fn decode_compiled_sheet_with_mode(
    bytes: &[u8],
    selector_mode: SelectorCheckMode,
    require_current: bool,
) -> Result<CompiledSheet, SheetParseError> {
    let mut r = BlobReader::new(bytes);
    if r.read_bytes(4)? != MAGIC_SHEET {
        return Err(bad("invalid ZCS1 magic in compiled style sheet blob"));
    }
    if r.read_u32()? != BLOB_ABI_HASH {
        return Err(bad("ABI hash mismatch in compiled style sheet blob"));
    }
    let sheet_flags = r.read_u8()?;
    if (sheet_flags & !0x01) != 0 {
        return Err(bad("unknown sheet flag bits in compiled style blob"));
    }
    let checked_current = (sheet_flags & 1) != 0;
    if require_current && !checked_current {
        return Err(bad(
            "compiled style sheet blob for CURRENT entry point is missing checked_current flag",
        ));
    }

    let mut strings = read_string_table(&mut r)?;
    let custom_names = read_custom_prop_table(&mut r, &mut strings)?;
    let pool_entries = read_pool_table(&mut r, &mut strings)?;
    let mut used_custom = vec![false; custom_names.len()];
    let mut used_pool = vec![0u8; pool_entries.len()];
    let selector_policy = if checked_current {
        SelectorDecodePolicy {
            max_nesting_depth: match selector_mode {
                SelectorCheckMode::Strict | SelectorCheckMode::StrictWithNesting => {
                    MAX_CURRENT_STRICT_SELECTOR_DEPTH
                }
                SelectorCheckMode::Lowered => MAX_CURRENT_LOWERED_SELECTOR_DEPTH,
            },
            max_combinator_chain: zenui_css::selector::MAX_COMBINATOR_CHAIN,
            enforce_no_nested_has: true,
        }
    } else {
        SelectorDecodePolicy {
            max_nesting_depth: MAX_FULL_CASCADE_SELECTOR_NESTING_DEPTH,
            max_combinator_chain: zenui_css::selector::MAX_COMBINATOR_CHAIN + 1,
            enforce_no_nested_has: false,
        }
    };

    // Section 4: Rules
    let rule_count = r.read_count_with_extra::<StagedRule>(
        MAX_PARSED_RULES_PER_SHEET,
        std::mem::size_of::<CompiledRule>()
            .saturating_add(std::mem::size_of::<PreparedRuleRelationPlan>()),
    )?;
    let mut staged_rules = Vec::with_capacity(rule_count);
    for _ in 0..rule_count {
        staged_rules.push(read_staged_rule(
            &mut r,
            &mut strings,
            selector_policy,
            &pool_entries,
            &mut used_custom,
            &mut used_pool,
        )?);
    }

    // Section 5: Properties, Keyframes, LayerOrder, Hooks, ThemeDefaults
    let prop_count = r.read_count_with_extra::<StagedPropertyRule>(
        MAX_PARSED_RULES_PER_SHEET,
        std::mem::size_of::<CompiledPropertyRule>(),
    )?;
    let mut staged_props = Vec::with_capacity(prop_count);
    for _ in 0..prop_count {
        staged_props.push(read_staged_property_rule(
            &mut r,
            &mut strings,
            &mut used_custom,
        )?);
    }

    let kf_count = r.read_count_with_extra::<StagedKeyframes>(
        MAX_PARSED_RULES_PER_SHEET,
        std::mem::size_of::<KeyframesDef>()
            .saturating_add(std::mem::size_of::<Arc<[Arc<RuleCondition>]>>())
            .saturating_add(std::mem::size_of::<Option<Arc<str>>>()),
    )?;
    let mut staged_kfs = Vec::with_capacity(kf_count);
    for _ in 0..kf_count {
        staged_kfs.push(read_staged_keyframes(
            &mut r,
            &mut strings,
            &pool_entries,
            &mut used_custom,
            &mut used_pool,
        )?);
    }

    let lo_count = r.read_count::<LayerOrderDecl>(MAX_PARSED_RULES_PER_SHEET)?;
    let mut layer_order = Vec::with_capacity(lo_count);
    for _ in 0..lo_count {
        let name = r.read_owned_str(&mut strings)?;
        validate_layer_name(&name)?;
        let conditions = read_conditions(&mut r, &mut strings)?;
        layer_order.push(LayerOrderDecl { name, conditions });
    }

    let hook_count = r.read_count::<String>(usize::MAX)?;
    let mut hooks = Vec::with_capacity(hook_count);
    for _ in 0..hook_count {
        let hook = r.read_owned_str(&mut strings)?;
        if hook.is_empty() {
            return Err(bad("empty class hook in compiled style blob"));
        }
        hooks.push(hook);
    }

    let td_count = r.read_count_with_extra::<(usize, Arc<str>)>(
        MAX_INTERNED_PROPERTIES,
        std::mem::size_of::<(CustomPropId, Arc<str>)>().saturating_add(32),
    )?;
    let mut seen_defaults = vec![false; custom_names.len()];
    let mut staged_defaults = Vec::with_capacity(td_count);
    for _ in 0..td_count {
        let p_idx = r.read_varint()?;
        let slot = used_custom
            .get_mut(p_idx)
            .ok_or_else(|| bad("theme default custom prop index out of range"))?;
        if seen_defaults[p_idx] {
            return Err(bad(
                "duplicate custom property in theme_defaults in compiled style blob",
            ));
        }
        seen_defaults[p_idx] = true;
        *slot = true;
        let val = strings.get(r.read_varint()?)?;
        if val.len() > super::value::MAX_INTERNED_VALUE_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
        }
        r.charge_bytes(val.len().saturating_add(24))?;
        staged_defaults.push((p_idx, Arc::<str>::from(val)));
    }
    r.expect_eof()?;

    strings.ensure_all_used()?;
    if used_custom.iter().any(|&u| !u) {
        return Err(bad(
            "unreferenced custom property entry in compiled style blob",
        ));
    }
    if used_pool.contains(&0) {
        return Err(bad("unreferenced value pool entry in compiled style blob"));
    }

    // 无论 `checked_current` 真假，均严格执行 `match_subject_directly` 的无条件 `:scope` 结构不变量。
    for sr in &staged_rules {
        if sr.match_subject_directly
            && (!sr.conditions.is_empty()
                || sr.layer.is_some()
                || sr.label.is_some()
                || !is_canonical_scope_selector(&sr.selector))
        {
            return Err(bad(
                "match_subject_directly requires unconditional `:scope` selector in compiled style blob",
            ));
        }
    }

    // Phase 1 ADR-0086 Tier-A 准入复核（零全局锁）：凡声称 `checked_current = true` 的载荷
    // 必须在触碰三张全局池之前通过 `CapabilityMatrix::CURRENT` 单源核验；`FULL_CASCADE` 载荷
    // 同样校验 `@property` 语法与初始值合法性，防止伪造载荷绕过构表过滤。
    if checked_current {
        validate_staged_sheet_for_current(
            &mut r,
            &layer_order,
            &staged_kfs,
            &staged_props,
            &staged_rules,
            &custom_names,
            &pool_entries,
            &used_pool,
            selector_mode,
        )?;
    } else {
        for sp in &staged_props {
            if let Some(iv) = sp.initial_value.as_deref() {
                r.check_css_tokenize_transient(iv, true, 3)?;
            }
            if !is_valid_full_cascade_property_parts(&sp.syntax, sp.initial_value.as_deref()) {
                return Err(bad(
                    "invalid FULL_CASCADE `@property` rule in compiled style blob",
                ));
            }
        }
    }

    // Phase 1 单源重建关系复合表与预备计划（仍在零全局锁阶段，在每次克隆前先记账，超限时立即中止零污染返回）。
    let mut staged_relations = StagedRelationCompounds::default();
    let mut prepared_plans = Vec::with_capacity(staged_rules.len());
    for sr in &staged_rules {
        let plan = staged_relations.stage_rule_budgeted(
            &sr.selector,
            &sr.conditions,
            sr.match_subject_directly,
            &mut r,
        )?;
        prepared_plans.push(plan);
    }

    // Phase 2: 单次三池原子提交（固定锁序 PROP_INTERNER -> VALUE_POOL -> RELATION_POOL）
    let (custom_ids, pool_ids, compound_ids) =
        Decl::commit_decoded_blob_tables(&custom_names, pool_entries, staged_relations.as_slice())?;

    let mut rules = Vec::with_capacity(staged_rules.len());
    for (sr, prepared_plan) in staged_rules.into_iter().zip(prepared_plans) {
        let decls: Arc<[Decl]> = sr
            .decls
            .into_iter()
            .map(|d| d.resolve(&custom_ids, &pool_ids))
            .collect();
        let plan = prepared_plan.commit(&compound_ids, staged_relations.as_slice());
        rules.push(CompiledRule {
            selector: sr.selector,
            conditions: sr.conditions,
            decls,
            rule_order: 0,
            layer: sr.layer,
            label: sr.label,
            match_subject_directly: sr.match_subject_directly,
            targets_descendants: sr.targets_descendants,
            descendant_filter: sr.descendant_filter,
            plan,
        });
    }
    let meta = finalize_compiled_rules_with_precomputed_filters(&mut rules);

    let properties: Vec<CompiledPropertyRule> = staged_props
        .into_iter()
        .map(|sp| CompiledPropertyRule {
            prop: RegisteredProperty {
                name: custom_ids[sp.prop_idx],
                syntax: sp.syntax,
                inherits: sp.inherits,
                initial_value: sp.initial_value,
            },
            conditions: sp.conditions,
            layer: sp.layer,
        })
        .collect();

    let mut keyframes = Vec::with_capacity(staged_kfs.len());
    let mut keyframe_conditions = Vec::with_capacity(staged_kfs.len());
    let mut keyframe_layers = Vec::with_capacity(staged_kfs.len());
    for sk in staged_kfs {
        let stops = sk
            .stops
            .into_iter()
            .map(|st| KeyframeStopDef {
                offsets_bp: st.offsets_bp,
                decls: st
                    .decls
                    .into_iter()
                    .map(|d| d.resolve(&custom_ids, &pool_ids))
                    .collect(),
            })
            .collect();
        keyframes.push(KeyframesDef {
            name: sk.name,
            stops,
        });
        keyframe_conditions.push(sk.conditions);
        keyframe_layers.push(sk.layer);
    }

    let mut sorted_defaults: BTreeMap<CustomPropId, Arc<str>> = BTreeMap::new();
    for (p_idx, v) in staged_defaults {
        sorted_defaults.insert(custom_ids[p_idx], v);
    }
    let theme_defaults: Arc<[(CustomPropId, Arc<str>)]> =
        Arc::from(sorted_defaults.into_iter().collect::<Vec<_>>());

    let (self_viewport_media, descendant_viewport_media) =
        extract_sheet_viewport_media_deps(&rules, &properties, &keyframe_conditions, &layer_order);

    Ok(CompiledSheet {
        data: Arc::new(CompiledSheetData {
            identity_id: next_sheet_identity_id(),
            rules,
            properties,
            keyframes,
            keyframe_conditions,
            keyframe_layers,
            hooks,
            layer_order,
            checked_current,
            theme_defaults,
            deps: meta.deps,
            targets_descendants: meta.targets_descendants,
            descendant_has_container_queries: meta.descendant_has_container_queries,
            pseudo_element_mask: meta.pseudo_element_mask,
            descendant_pseudo_element_mask: meta.descendant_pseudo_element_mask,
            self_viewport_media,
            descendant_viewport_media,
        }),
    })
}

/// 从 `ZCI1` 编译期二进制载荷水合 [`InlineDecl`] 切片（两阶段事务提交，失败零池污染）。
pub fn decode_inline_decls(bytes: &[u8]) -> Result<Vec<InlineDecl>, SheetParseError> {
    decode_inline_decls_checked(bytes, false)
}

/// 按 `require_current` 策略从 `ZCI1` 载荷水合 [`InlineDecl`] 切片。
///
/// `InlineDecl::from_compiled_blob_cached`（静态 `style="..."` 宏入口）强制 `require_current = true`，
/// 任何声明缺失 `checked_current` 标志位时在 Phase 1 触碰全局池之前立即拒绝。
pub(crate) fn decode_inline_decls_checked(
    bytes: &[u8],
    require_current: bool,
) -> Result<Vec<InlineDecl>, SheetParseError> {
    let mut r = BlobReader::new(bytes);
    if r.read_bytes(4)? != MAGIC_INLINE {
        return Err(bad("invalid ZCI1 magic in compiled inline style blob"));
    }
    if r.read_u32()? != BLOB_ABI_HASH {
        return Err(bad("ABI hash mismatch in compiled inline style blob"));
    }
    let mut strings = read_string_table(&mut r)?;
    let custom_names = read_custom_prop_table(&mut r, &mut strings)?;
    let pool_entries = read_pool_table(&mut r, &mut strings)?;
    let mut used_custom = vec![false; custom_names.len()];
    let mut used_pool = vec![0u8; pool_entries.len()];

    let decl_count = r.read_count_with_extra::<(bool, StagedDecl)>(
        usize::MAX,
        std::mem::size_of::<InlineDecl>(),
    )?;
    let mut staged = Vec::with_capacity(decl_count);
    for _ in 0..decl_count {
        let checked_current = r.read_bool()?;
        if require_current && !checked_current {
            return Err(bad(
                "compiled inline style blob for CURRENT entry point is missing checked_current flag",
            ));
        }
        let decl = read_staged_decl(&mut r, &pool_entries, &mut used_custom, &mut used_pool)?;
        staged.push((checked_current, decl));
    }
    r.expect_eof()?;

    strings.ensure_all_used()?;
    if used_custom.iter().any(|&u| !u) {
        return Err(bad(
            "unreferenced custom property entry in compiled inline blob",
        ));
    }
    if used_pool.contains(&0) {
        return Err(bad("unreferenced value pool entry in compiled inline blob"));
    }

    {
        let mut cache = CurrentValidationCache::new(&mut r, pool_entries.len())?;
        for &(checked_current, decl) in &staged {
            if checked_current {
                validate_staged_decl_for_current(
                    &mut r,
                    decl,
                    &custom_names,
                    &pool_entries,
                    &used_pool,
                    RuleTargetContext::INLINE,
                    &mut cache,
                )?;
            }
        }
    }

    let (custom_ids, pool_ids, _) =
        Decl::commit_decoded_blob_tables(&custom_names, pool_entries, &[])?;
    Ok(staged
        .into_iter()
        .map(|(checked, d)| {
            InlineDecl::from_decoded_decl(d.resolve(&custom_ids, &pool_ids), checked)
        })
        .collect())
}

fn read_string_table<'a>(r: &mut BlobReader<'a>) -> Result<StringTable<'a>, SheetParseError> {
    let count = r.read_count_with_extra::<&str>(usize::MAX, std::mem::size_of::<bool>())?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let len = r.read_varint()?;
        let raw = r.read_bytes(len)?;
        let s = std::str::from_utf8(raw)
            .map_err(|_| bad("invalid UTF-8 in compiled style blob string table"))?;
        out.push(s);
    }
    Ok(StringTable::new(out))
}

fn read_custom_prop_table<'a>(
    r: &mut BlobReader<'a>,
    strings: &mut StringTable<'a>,
) -> Result<Vec<&'a str>, SheetParseError> {
    // 计入 Phase 1 (`seen`/`used_custom`/`seen_defaults`) 与 Phase 2 (`PROP_INTERNER` 桶表 + `PROP_NAMES` + `custom_ids`) 固定开销。
    let extra = 24usize
        .saturating_add(48)
        .saturating_add(std::mem::size_of::<&str>())
        .saturating_add(std::mem::size_of::<bool>().saturating_mul(2))
        .saturating_add(std::mem::size_of::<CustomPropId>());
    let count = r.read_count_with_extra::<&str>(MAX_INTERNED_PROPERTIES, extra)?;
    let mut out = Vec::with_capacity(count);
    let mut seen: HashSet<&'a str> = HashSet::with_capacity(count);
    for _ in 0..count {
        let name = strings.get(r.read_varint()?)?;
        // 必须先于 `UnknownProperty(name.to_owned())` 拦截超长名称，防止 70 MiB 伪造非法名触发无界错误串克隆。
        if name.len() > MAX_INTERNED_NAME_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
                InternCapacityError,
            )));
        }
        if !PropertyId::is_valid_custom_name(name) {
            return Err(SheetParseError::Intern(DeclInternError::UnknownProperty(
                name.to_owned(),
            )));
        }
        if !seen.insert(name) {
            return Err(bad(
                "duplicate custom property name in compiled style blob table",
            ));
        }
        r.charge_bytes(name.len())?;
        out.push(name);
    }
    Ok(out)
}

fn read_pool_table(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<Vec<StagedBlobPoolEntry>, SheetParseError> {
    let extra = 24usize
        .saturating_add(std::mem::size_of::<u8>())
        .saturating_add(std::mem::size_of::<ValuePoolId>());
    let count = r.read_count_with_extra::<StagedBlobPoolEntry>(MAX_INTERNED_VALUES, extra)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let kind = r.read_u8()?;
        let entry = match kind {
            0 => {
                let raw = opt_str_at(strings, r.read_opt_varint()?)?;
                if let Some(raw_str) = raw {
                    if raw_str.len() > MAX_INTERNED_VALUE_BYTES {
                        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                    }
                    // `prepare_css` 保留 `raw` 副本并编码进 `key`，预先按 2× 计费防 OOM。
                    r.charge_bytes(raw_str.len().saturating_mul(2).saturating_add(32))?;
                }
                let value = read_css_value(r, strings, raw.is_none())?;
                if let Some(raw_str) = raw {
                    r.check_css_tokenize_transient(raw_str, true, 3)?;
                    validate_canonical_css_raw_matches_value(raw_str, &value)?;
                }
                let entry = StagedBlobPoolEntry::prepare_css(value, raw)?;
                if raw.is_none() && entry.has_var_or_attr() {
                    return Err(bad(
                        "pooled var()/attr() value requires canonical raw text in compiled style blob",
                    ));
                }
                let raw_len = raw.map_or(0, str::len);
                r.charge_bytes(
                    entry
                        .encoded_key_len()
                        .saturating_sub(raw_len)
                        .saturating_add(entry.direct_var_bytes()),
                )?;
                entry
            }
            1 => {
                let blob_has_var_or_attr = r.read_bool()?;
                let raw = strings.get(r.read_varint()?)?;
                let author_raw = strings.get(r.read_varint()?)?;
                if raw.len() > MAX_INTERNED_VALUE_BYTES
                    || author_raw.len() > MAX_INTERNED_VALUE_BYTES
                {
                    return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
                }
                // `prepare_custom` 会将 `raw` 与 `author_raw` 分别复制进字段及复合去重键（2×），
                // 先于解码与词法化记账阻断预词法 OOM 放大。
                let est = raw
                    .len()
                    .saturating_add(author_raw.len())
                    .saturating_mul(2)
                    .saturating_add(64);
                r.charge_bytes(est)?;
                let value = read_css_value(r, strings, false)?;
                if matches!(value, CssValue::Empty | CssValue::Wide(_)) {
                    return Err(bad(
                        "empty or CSS-wide custom property must use inline Value in compiled style blob",
                    ));
                }
                if author_raw != raw {
                    r.check_css_tokenize_transient(author_raw, false, 2)?;
                    let author_tokens = tokenize_and_validate_custom_raw(author_raw)?;
                    if render_tokens_raw(&author_tokens) != raw {
                        return Err(bad(
                            "custom property author_raw disagrees with canonical raw in compiled style blob",
                        ));
                    }
                }
                r.check_css_tokenize_transient(raw, true, 3)?;
                let raw_tokens = tokenize_and_validate_custom_raw(raw)?;
                if render_tokens_raw(&raw_tokens) != raw {
                    return Err(bad(
                        "non-canonical custom property raw text in compiled style blob",
                    ));
                }
                check_tokens_match_css_value(raw, &raw_tokens, &value, false)?;
                drop(raw_tokens);
                let entry = StagedBlobPoolEntry::prepare_custom(value, raw, author_raw)?;
                if entry.has_var_or_attr() != blob_has_var_or_attr {
                    return Err(bad(
                        "custom property has_var_or_attr flag disagrees with decoded value in compiled style blob",
                    ));
                }
                let extra_key = entry
                    .encoded_key_len()
                    .saturating_sub(raw.len().saturating_add(author_raw.len()));
                r.charge_bytes(extra_key)?;
                entry
            }
            _ => return Err(bad("invalid pool entry tag in compiled style blob")),
        };
        out.push(entry);
    }
    Ok(out)
}

fn read_staged_decl(
    r: &mut BlobReader<'_>,
    pool_entries: &[StagedBlobPoolEntry],
    used_custom: &mut [bool],
    used_pool: &mut [u8],
) -> Result<StagedDecl, SheetParseError> {
    let header = r.read_u8()?;
    let important = (header & (1 << 7)) != 0;
    let is_custom = (header & (1 << 6)) != 0;
    if (header & 0x3f) != 0 {
        return Err(bad(
            "unknown declaration header bits in compiled style blob",
        ));
    }
    let prop = if is_custom {
        let idx = r.read_varint()?;
        let slot = used_custom
            .get_mut(idx)
            .ok_or_else(|| bad("custom prop index out of range in compiled style blob"))?;
        *slot = true;
        StagedProp::Custom(idx)
    } else {
        let raw_std = r.read_u16()? as usize;
        let std_prop = StandardProperty::ALL
            .get(raw_std)
            .copied()
            .ok_or_else(|| bad("standard property index out of range in compiled style blob"))?;
        StagedProp::Standard(std_prop)
    };
    let val = match r.read_u8()? {
        0 => StagedVal::Inline(Value::Empty),
        1 => {
            let kw = u8_to_wide_kw(r.read_u8()?)
                .ok_or_else(|| bad("invalid wide keyword tag in compiled style blob"))?;
            StagedVal::Inline(Value::Wide(kw))
        }
        2 => StagedVal::Inline(Value::Number(read_f32_bits(r)?)),
        3 => StagedVal::Inline(Value::Percentage(read_f32_bits(r)?)),
        4 => {
            let bits = read_f32_bits(r)?;
            let unit = u8_to_compact_unit(r.read_u8()?)
                .ok_or_else(|| bad("invalid compact unit tag in compiled style blob"))?;
            StagedVal::Inline(Value::Dimension(bits, unit))
        }
        5 => {
            let b = r.read_bytes(4)?;
            StagedVal::Inline(Value::Color(CompactColor::Srgba([b[0], b[1], b[2], b[3]])))
        }
        6 => {
            let idx = r.read_u8()?;
            let id = NamedColorId::from_raw_index(idx)
                .ok_or_else(|| bad("invalid named color index in compiled style blob"))?;
            StagedVal::Inline(Value::Color(CompactColor::Named(id)))
        }
        7 => StagedVal::Inline(Value::Color(CompactColor::CurrentColor)),
        8 => {
            let sys = u8_to_sys_color(r.read_u8()?)
                .ok_or_else(|| bad("invalid system color tag in compiled style blob"))?;
            StagedVal::Inline(Value::Color(CompactColor::System(sys)))
        }
        9 => {
            let n = read_f32_bits(r)?;
            let d = read_f32_bits(r)?;
            StagedVal::Inline(Value::Ratio(n, d))
        }
        tag @ 10..=14 => {
            let idx = r.read_varint()?;
            let entry = pool_entries
                .get(idx)
                .ok_or_else(|| bad("pool value index out of range in compiled style blob"))?;
            used_pool[idx] = used_pool[idx].saturating_add(1).min(2);
            let ptag = match tag {
                10 => {
                    if entry.is_custom()
                        || entry.raw_var_text().is_some()
                        || !matches!(entry.css_value(), CssValue::Ident(_))
                    {
                        return Err(bad("pool entry tag mismatch for Ident value"));
                    }
                    PoolValueTag::Ident
                }
                11 => {
                    if entry.is_custom() || !matches!(entry.css_value(), CssValue::Var { .. }) {
                        return Err(bad("pool entry tag mismatch for Var value"));
                    }
                    PoolValueTag::Var
                }
                12 => {
                    if entry.is_custom() || !matches!(entry.css_value(), CssValue::Calc(_)) {
                        return Err(bad("pool entry tag mismatch for Calc value"));
                    }
                    PoolValueTag::Calc
                }
                13 => {
                    if entry.is_custom()
                        || matches!(
                            entry.css_value(),
                            CssValue::Empty
                                | CssValue::Wide(_)
                                | CssValue::Ident(_)
                                | CssValue::Var { .. }
                                | CssValue::Calc(_)
                        )
                    {
                        return Err(bad("pool entry tag mismatch for Complex value"));
                    }
                    PoolValueTag::Complex
                }
                14 => {
                    if !entry.is_custom() {
                        return Err(bad("pool entry tag mismatch for CustomRaw value"));
                    }
                    PoolValueTag::CustomRaw
                }
                _ => unreachable!(),
            };
            StagedVal::Pool(ptag, idx)
        }
        _ => return Err(bad("invalid value tag in compiled style blob")),
    };
    match (prop, val) {
        (
            StagedProp::Custom(_),
            StagedVal::Inline(Value::Empty | Value::Wide(_))
            | StagedVal::Pool(PoolValueTag::CustomRaw, _),
        ) => {}
        (StagedProp::Custom(_), _) => {
            return Err(bad(
                "custom property declaration carries non-custom value tag in compiled style blob",
            ));
        }
        (StagedProp::Standard(_), StagedVal::Inline(Value::Empty)) => {
            return Err(bad(
                "standard property declaration cannot carry Value::Empty in compiled style blob",
            ));
        }
        (StagedProp::Standard(_), StagedVal::Pool(PoolValueTag::CustomRaw, _)) => {
            return Err(bad(
                "standard property declaration carries CustomRaw value tag in compiled style blob",
            ));
        }
        (StagedProp::Standard(_), _) => {}
    }
    Ok(StagedDecl {
        prop,
        val,
        important,
    })
}

fn read_f32_bits(r: &mut BlobReader<'_>) -> Result<F32Bits, SheetParseError> {
    let raw = r.read_u32()?;
    let val = f32::from_bits(raw);
    F32Bits::from_f64_exact(f64::from(val))
        .ok_or(SheetParseError::Intern(DeclInternError::NonFiniteNumber))
}

fn read_staged_rule(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    selector_policy: SelectorDecodePolicy,
    pool_entries: &[StagedBlobPoolEntry],
    used_custom: &mut [bool],
    used_pool: &mut [u8],
) -> Result<StagedRule, SheetParseError> {
    let flags = r.read_u8()?;
    if (flags & !0x01) != 0 {
        return Err(bad("unknown rule flag bits in compiled style blob"));
    }
    let match_subject_directly = (flags & 1) != 0;
    let layer = r.read_opt_arc_str(strings)?;
    if let Some(ref l) = layer {
        validate_layer_name(l)?;
    }
    let label = r.read_opt_owned_str(strings)?;
    let selector = read_selector_list(r, strings, selector_policy)?;
    let (targets_descendants, descendant_filter) = if match_subject_directly {
        (false, None)
    } else {
        build_rule_descendant_filter_budgeted(&selector, label.as_deref(), &mut |bytes| {
            r.charge_bytes(bytes)
        })?
    };
    let conditions = read_conditions(r, strings)?;
    let decl_count =
        r.read_count_with_extra::<StagedDecl>(usize::MAX, std::mem::size_of::<Decl>())?;
    let mut decls = Vec::with_capacity(decl_count);
    for _ in 0..decl_count {
        decls.push(read_staged_decl(r, pool_entries, used_custom, used_pool)?);
    }
    Ok(StagedRule {
        match_subject_directly,
        layer,
        label,
        selector,
        targets_descendants,
        descendant_filter,
        conditions,
        decls,
    })
}

fn read_staged_property_rule(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    used_custom: &mut [bool],
) -> Result<StagedPropertyRule, SheetParseError> {
    let prop_idx = r.read_varint()?;
    let slot = used_custom
        .get_mut(prop_idx)
        .ok_or_else(|| bad("@property custom prop index out of range in compiled style blob"))?;
    *slot = true;
    let syntax = read_property_syntax(r, strings)?;
    let inherits = r.read_bool()?;
    let initial_value = match opt_str_at(strings, r.read_opt_varint()?)? {
        None => None,
        Some(v) => {
            if v.len() > super::value::MAX_INTERNED_VALUE_BYTES {
                return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
            }
            r.charge_bytes(v.len())?;
            r.check_css_tokenize_transient(v, true, 3)?;
            Some(v.to_owned())
        }
    };
    let conditions = read_conditions(r, strings)?;
    let layer = r.read_opt_arc_str(strings)?;
    if let Some(ref l) = layer {
        validate_layer_name(l)?;
    }
    Ok(StagedPropertyRule {
        prop_idx,
        syntax,
        inherits,
        initial_value,
        conditions,
        layer,
    })
}

fn read_property_syntax_atom(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    tag: u8,
    allow_transform_list: bool,
) -> Result<PropertySyntax, SheetParseError> {
    match tag {
        1 => Ok(PropertySyntax::Length),
        2 => Ok(PropertySyntax::Percentage),
        3 => Ok(PropertySyntax::LengthPercentage),
        4 => Ok(PropertySyntax::Color),
        5 => Ok(PropertySyntax::Number),
        6 => Ok(PropertySyntax::Integer),
        7 => Ok(PropertySyntax::Angle),
        8 => Ok(PropertySyntax::Time),
        9 => Ok(PropertySyntax::Resolution),
        10 => Ok(PropertySyntax::CustomIdent),
        11 => Ok(PropertySyntax::StringVal),
        12 => Ok(PropertySyntax::Url),
        13 => Ok(PropertySyntax::Image),
        14 => Ok(PropertySyntax::TransformFunction),
        15 if allow_transform_list => Ok(PropertySyntax::TransformList),
        16 => {
            let s = r.read_owned_str(strings)?;
            if s.is_empty()
                || (s.len() <= 16
                    && matches!(
                        s.to_ascii_lowercase().as_str(),
                        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
                    ))
            {
                return Err(bad(
                    "invalid literal ident in `@property` syntax in compiled style blob",
                ));
            }
            Ok(PropertySyntax::Ident(s))
        }
        _ => Err(bad(
            "invalid property syntax atom tag in compiled style blob",
        )),
    }
}

fn read_property_syntax_component(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    tag: u8,
) -> Result<PropertySyntax, SheetParseError> {
    if tag == 18 {
        r.charge_bytes(std::mem::size_of::<PropertySyntax>())?;
        let mult = match r.read_u8()? {
            0 => '+',
            1 => '#',
            _ => return Err(bad("invalid property syntax multiplier tag")),
        };
        let inner_tag = r.read_u8()?;
        let inner = read_property_syntax_atom(r, strings, inner_tag, false)?;
        Ok(PropertySyntax::Multiplier(Box::new(inner), mult))
    } else {
        read_property_syntax_atom(r, strings, tag, true)
    }
}

fn read_property_syntax(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<PropertySyntax, SheetParseError> {
    match r.read_u8()? {
        0 => Ok(PropertySyntax::Universal),
        17 => {
            let n = r.read_count::<PropertySyntax>(usize::MAX)?;
            if n < 2 {
                return Err(bad(
                    "`PropertySyntax::Union` requires at least two branches in compiled style blob",
                ));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                let branch_tag = r.read_u8()?;
                items.push(read_property_syntax_component(r, strings, branch_tag)?);
            }
            Ok(PropertySyntax::Union(items))
        }
        tag => read_property_syntax_component(r, strings, tag),
    }
}

fn read_staged_keyframes(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    pool_entries: &[StagedBlobPoolEntry],
    used_custom: &mut [bool],
    used_pool: &mut [u8],
) -> Result<StagedKeyframes, SheetParseError> {
    let name = r.read_owned_str(strings)?;
    if name.is_empty() {
        return Err(bad(
            "`@keyframes` name must be non-empty in compiled style blob",
        ));
    }
    let stop_count = r.read_count_with_extra::<StagedKeyframeStop>(
        zenui_css::at_rule::MAX_KEYFRAME_STOPS,
        std::mem::size_of::<KeyframeStopDef>(),
    )?;
    let mut stops = Vec::with_capacity(stop_count);
    let mut total_decls = 0usize;
    for _ in 0..stop_count {
        let off_count = r.read_count::<u32>(zenui_css::at_rule::MAX_KEYFRAME_OFFSETS_PER_STOP)?;
        if off_count == 0 {
            return Err(bad("keyframe stop must contain at least one offset"));
        }
        let mut offsets_bp = Vec::with_capacity(off_count);
        for _ in 0..off_count {
            let bp = u32::try_from(r.read_varint()?)
                .map_err(|_| bad("keyframe offset overflow in compiled style blob"))?;
            if bp > 1_000_000 {
                return Err(bad("keyframe offset out of range 0..=1_000_000"));
            }
            offsets_bp.push(bp);
        }
        let decl_count = r.read_count_with_extra::<StagedDecl>(
            MAX_KEYFRAME_DECLS_PER_RULE,
            std::mem::size_of::<Decl>(),
        )?;
        total_decls = total_decls.saturating_add(decl_count);
        if total_decls > MAX_KEYFRAME_DECLS_PER_RULE {
            return Err(bad("`@keyframes` declaration count exceeds limit"));
        }
        let mut decls = Vec::with_capacity(decl_count);
        for _ in 0..decl_count {
            let decl = read_staged_decl(r, pool_entries, used_custom, used_pool)?;
            if decl.important {
                return Err(bad("`!important` is not allowed in `@keyframes`"));
            }
            decls.push(decl);
        }
        stops.push(StagedKeyframeStop { offsets_bp, decls });
    }
    let conditions = read_conditions(r, strings)?;
    let layer = r.read_opt_arc_str(strings)?;
    if let Some(ref l) = layer {
        validate_layer_name(l)?;
    }
    Ok(StagedKeyframes {
        name,
        stops,
        conditions,
        layer,
    })
}

/// Phase 1 `CURRENT` 准入复核去重缓存（全程受 `BlobReader` 堆预算严格约束）：
/// - 每条驻留池项最多校验/序列化一次，阻断重复引用单条大池项触发的 O(N×M) CPU/分配放大；
/// - 仅被单条声明引用的池项采用用完即弃的定界临时序列化串，避免同时滞留多份大序列化串；
/// - 共享 `@supports` 块的相同叶子条件最多词法化求值一次，每次扩容与词法峰值均向 `BlobReader` 记账。
struct CurrentValidationCache<'a> {
    custom_pool_checked: Vec<bool>,
    serialized_pool_raw: HashMap<usize, String>,
    std_pool_checked: HashSet<(usize, StandardProperty, RuleTargetContext)>,
    supports_decl: HashMap<(&'a str, &'a str), bool>,
    supports_sel: HashMap<&'a str, bool>,
}

impl<'a> CurrentValidationCache<'a> {
    fn new(r: &mut BlobReader<'_>, pool_len: usize) -> Result<Self, SheetParseError> {
        r.charge_bytes(pool_len.saturating_mul(std::mem::size_of::<bool>()))?;
        Ok(Self {
            custom_pool_checked: vec![false; pool_len],
            serialized_pool_raw: HashMap::new(),
            std_pool_checked: HashSet::new(),
            supports_decl: HashMap::new(),
            supports_sel: HashMap::new(),
        })
    }

    fn check_supports_syntax_and_active(
        &mut self,
        r: &mut BlobReader<'_>,
        conditions: &'a [Arc<RuleCondition>],
    ) -> Result<bool, SheetParseError> {
        let mut active = true;
        for cond in conditions {
            if let RuleCondition::Supports(sup) = cond.as_ref() {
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
        }
        Ok(active)
    }
}

fn validate_staged_decl_for_current(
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
fn validate_staged_sheet_for_current(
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

#[cfg(test)]
#[path = "blob_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "blob_security_tests.rs"]
mod security_tests;

#[cfg(test)]
#[path = "blob_security_extra_tests.rs"]
mod security_extra_tests;

#[cfg(test)]
#[path = "blob_security_wire_tests.rs"]
mod security_wire_tests;
