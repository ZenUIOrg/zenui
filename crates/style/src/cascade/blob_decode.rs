//! 编译期样式表（`ZCS1`）与内联声明（`ZCI1`）零解析二进制解码与两阶段原子水合器。
//!
//! - **Phase 1（零全局锁）**：严格校验魔数、ABI 指纹、UTF-8、数组索引、有限浮点数、嵌套深度、
//!   字符串/键长上限及局部关系复合选择器规范化，全程零 CSS 词法/语法解析调用；
//! - **Phase 2（单次三池原子提交）**：严格按固定锁序（`PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`）
//!   预检三池剩余容量并一次性提交，任一错误均保证三池零污染。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use zenui_css::at_rule::{MAX_KEYFRAME_DECLS_PER_RULE, MAX_PARSED_RULES_PER_SHEET};
use zenui_css::parser::{LayerOrderDecl, RuleCondition};
use zenui_css::selector::{CompoundSelector, SelectorList};
use zenui_css::value::CssValue;

use super::InlineDecl;
use super::blob_codec::{
    BLOB_ABI_HASH, BlobReader, MAGIC_INLINE, MAGIC_SHEET, check_depth, u8_to_compact_unit,
    u8_to_relation_axis, u8_to_sys_color, u8_to_wide_kw,
};
use super::capability::{
    CapabilityMatrix, RuleTargetContext, SelectorCheckMode, layer_unsupported_error,
};
use super::capability_resolve::{
    check_custom_decl_raw_for_current, check_standard_decl_parts_for_current,
    check_supports_syntax_and_active,
};
use super::deps::{RelationAxis, RelationDeps, RuleRelationPlan};
use super::facts::PseudoStateFlags;
use super::property::{
    CustomPropId, InternCapacityError, MAX_INTERNED_NAME_BYTES, PropertyId, StandardProperty,
};
use super::property_syntax::check_registered_property_parts_for_current;
use super::relation::{MAX_INTERNED_RELATION_COMPOUNDS, try_canonicalize_local_compound};
use super::sheet::{
    CascadeSpecificity, CompiledPropertyRule, CompiledRule, CompiledSheet, CompiledSheetData,
    KeyframeStopDef, KeyframesDef, PropertySyntax, RegisteredProperty, SheetParseError,
    next_sheet_identity_id,
};
use super::sheet_descendant::DescendantSelectorFilter;
use super::types::PseudoElementMask;
use super::value::{
    CompactColor, Decl, DeclInternError, F32Bits, NamedColorId, PoolValueTag, StagedBlobPoolEntry,
    Value, ValuePoolId,
};
use super::viewport_deps::{MediaDprExpr, ViewportMediaDeps};

#[path = "blob_decode_ast.rs"]
mod ast;
use ast::{read_compound_selector, read_conditions, read_css_value, read_selector_list};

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

struct StagedRelationPlan {
    self_states: PseudoStateFlags,
    has_structural_selectors: bool,
    has_container_queries: bool,
    has_sibling_relation_selectors: bool,
    has_sibling_position_selectors: bool,
    has_complex_has_selectors: bool,
    has_filterable_subbranches: bool,
    axes: Vec<(RelationAxis, usize)>,
    extra_lookup: Vec<usize>,
}

struct StagedRule {
    match_subject_directly: bool,
    targets_descendants: bool,
    rule_order: u32,
    layer: Option<Arc<str>>,
    label: Option<String>,
    selector: SelectorList,
    descendant_filter: Option<Arc<DescendantSelectorFilter>>,
    conditions: Arc<[Arc<RuleCondition>]>,
    decls: Vec<StagedDecl>,
    plan: StagedRelationPlan,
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

pub(super) fn str_at<'a>(strings: &'a [&'a str], idx: usize) -> Result<&'a str, SheetParseError> {
    strings
        .get(idx)
        .copied()
        .ok_or_else(|| bad("string index out of range in compiled style blob"))
}

pub(super) fn opt_str_at<'a>(
    strings: &'a [&'a str],
    idx: Option<usize>,
) -> Result<Option<&'a str>, SheetParseError> {
    match idx {
        None => Ok(None),
        Some(i) => Ok(Some(str_at(strings, i)?)),
    }
}

/// 从 `ZCS1` 编译期二进制载荷零解析水合 [`CompiledSheet`]（两阶段事务提交，失败零池污染）。
pub fn decode_compiled_sheet(bytes: &[u8]) -> Result<CompiledSheet, SheetParseError> {
    decode_compiled_sheet_with_mode(bytes, SelectorCheckMode::Lowered)
}

/// 按指定 [`SelectorCheckMode`] 从 `ZCS1` 载荷零解析水合 [`CompiledSheet`]。
///
/// `Sheet::scope_compiled_blob`（作者 `css!`）使用 [`SelectorCheckMode::Strict`]，
/// `Sheet::interned_compiled_blob`（Tailwind 下沉）使用 [`SelectorCheckMode::Lowered`]。
pub(crate) fn decode_compiled_sheet_with_mode(
    bytes: &[u8],
    selector_mode: SelectorCheckMode,
) -> Result<CompiledSheet, SheetParseError> {
    let mut r = BlobReader::new(bytes);
    if r.read_bytes(4)? != MAGIC_SHEET {
        return Err(bad("invalid ZCS1 magic in compiled style sheet blob"));
    }
    if r.read_u32()? != BLOB_ABI_HASH {
        return Err(bad("ABI hash mismatch in compiled style sheet blob"));
    }
    let sheet_flags = r.read_u8()?;
    if (sheet_flags & !0x07) != 0 {
        return Err(bad("unknown sheet flag bits in compiled style blob"));
    }
    let checked_current = (sheet_flags & (1 << 0)) != 0;
    let targets_descendants = (sheet_flags & (1 << 1)) != 0;
    let descendant_has_container_queries = (sheet_flags & (1 << 2)) != 0;
    let pseudo_mask_bits = r.read_u8()?;
    let desc_pseudo_mask_bits = r.read_u8()?;
    if (pseudo_mask_bits & !0x0f) != 0 || (desc_pseudo_mask_bits & !0x0f) != 0 {
        return Err(bad(
            "unknown pseudo-element mask bits in compiled style blob",
        ));
    }
    let pseudo_element_mask = PseudoElementMask::from_bits(pseudo_mask_bits);
    let descendant_pseudo_element_mask = PseudoElementMask::from_bits(desc_pseudo_mask_bits);

    let strings = read_string_table(&mut r)?;
    let custom_names = read_custom_prop_table(&mut r, &strings)?;
    let pool_entries = read_pool_table(&mut r, &strings)?;
    let compounds = read_compound_table(&mut r, &strings)?;

    // Section 5: Rules
    let rule_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut staged_rules = Vec::with_capacity(rule_count);
    for _ in 0..rule_count {
        staged_rules.push(read_staged_rule(
            &mut r,
            &strings,
            custom_names.len(),
            &pool_entries,
            compounds.len(),
        )?);
    }

    // Section 6: Properties, Keyframes, LayerOrder, Hooks, ThemeDefaults
    let prop_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut staged_props = Vec::with_capacity(prop_count);
    for _ in 0..prop_count {
        staged_props.push(read_staged_property_rule(
            &mut r,
            &strings,
            custom_names.len(),
        )?);
    }

    let kf_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut staged_kfs = Vec::with_capacity(kf_count);
    for _ in 0..kf_count {
        staged_kfs.push(read_staged_keyframes(
            &mut r,
            &strings,
            custom_names.len(),
            &pool_entries,
        )?);
    }

    let lo_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut layer_order = Vec::with_capacity(lo_count);
    for _ in 0..lo_count {
        let name = str_at(&strings, r.read_varint()?)?.to_owned();
        let conditions = read_conditions(&mut r, &strings, 0)?;
        layer_order.push(LayerOrderDecl { name, conditions });
    }

    let hook_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut hooks = Vec::with_capacity(hook_count);
    for _ in 0..hook_count {
        hooks.push(str_at(&strings, r.read_varint()?)?.to_owned());
    }

    let td_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut staged_defaults = Vec::with_capacity(td_count);
    for _ in 0..td_count {
        let p_idx = r.read_varint()?;
        if p_idx >= custom_names.len() {
            return Err(bad("theme default custom prop index out of range"));
        }
        let val = str_at(&strings, r.read_varint()?)?;
        if val.len() > super::value::MAX_INTERNED_VALUE_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
        }
        staged_defaults.push((p_idx, Arc::<str>::from(val)));
    }

    // Section 7: ViewportMediaDeps
    let self_viewport_media = read_viewport_media_deps(&mut r, &strings)?;
    let descendant_viewport_media = read_viewport_media_deps(&mut r, &strings)?;
    r.expect_eof()?;

    if targets_descendants != staged_rules.iter().any(|rule| rule.targets_descendants) {
        return Err(bad(
            "targets_descendants flag mismatch in compiled style blob",
        ));
    }

    // Phase 1 ADR-0086 Tier-A 准入复核（零全局锁）：凡声称 `checked_current = true` 的载荷
    // 必须在触碰三张全局池之前通过 `CapabilityMatrix::CURRENT` 单源核验，防止伪造标志位绕过门禁。
    if checked_current {
        validate_staged_sheet_for_current(
            &layer_order,
            &staged_kfs,
            &staged_props,
            &staged_rules,
            &custom_names,
            &pool_entries,
            selector_mode,
        )?;
    }

    // Phase 2: 单次三池原子提交（固定锁序 PROP_INTERNER -> VALUE_POOL -> RELATION_POOL）
    let (custom_ids, pool_ids, compound_ids) =
        Decl::commit_decoded_blob_tables(&custom_names, pool_entries, &compounds)?;

    let mut deps = RelationDeps::default();
    let mut rules = Vec::with_capacity(staged_rules.len());
    for sr in staged_rules {
        let decls: Arc<[Decl]> = sr
            .decls
            .into_iter()
            .map(|d| d.resolve(&custom_ids, &pool_ids))
            .collect();
        let plan = build_decoded_relation_plan(sr.plan, &compound_ids, &compounds);
        deps.union_with(&plan.deps);
        rules.push(CompiledRule {
            selector: sr.selector,
            conditions: sr.conditions,
            decls,
            rule_order: sr.rule_order,
            layer: sr.layer,
            label: sr.label,
            match_subject_directly: sr.match_subject_directly,
            targets_descendants: sr.targets_descendants,
            descendant_filter: sr.descendant_filter,
            plan,
        });
    }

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
            deps,
            targets_descendants,
            descendant_has_container_queries,
            pseudo_element_mask,
            descendant_pseudo_element_mask,
            self_viewport_media,
            descendant_viewport_media,
        }),
    })
}

/// 从 `ZCI1` 编译期二进制载荷零解析水合 [`InlineDecl`] 切片（两阶段事务提交，失败零池污染）。
pub fn decode_inline_decls(bytes: &[u8]) -> Result<Vec<InlineDecl>, SheetParseError> {
    let mut r = BlobReader::new(bytes);
    if r.read_bytes(4)? != MAGIC_INLINE {
        return Err(bad("invalid ZCI1 magic in compiled inline style blob"));
    }
    if r.read_u32()? != BLOB_ABI_HASH {
        return Err(bad("ABI hash mismatch in compiled inline style blob"));
    }
    let strings = read_string_table(&mut r)?;
    let custom_names = read_custom_prop_table(&mut r, &strings)?;
    let pool_entries = read_pool_table(&mut r, &strings)?;

    let decl_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut staged = Vec::with_capacity(decl_count);
    for _ in 0..decl_count {
        let checked_current = r.read_bool()?;
        let decl = read_staged_decl(&mut r, custom_names.len(), &pool_entries)?;
        staged.push((checked_current, decl));
    }
    r.expect_eof()?;

    for &(checked_current, decl) in &staged {
        if checked_current {
            validate_staged_decl_for_current(
                decl,
                &custom_names,
                &pool_entries,
                RuleTargetContext::INLINE,
            )?;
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

fn read_string_table<'a>(r: &mut BlobReader<'a>) -> Result<Vec<&'a str>, SheetParseError> {
    let count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let len = r.read_varint()?;
        let raw = r.read_bytes(len)?;
        let s = std::str::from_utf8(raw)
            .map_err(|_| bad("invalid UTF-8 in compiled style blob string table"))?;
        out.push(s);
    }
    Ok(out)
}

fn read_custom_prop_table<'a>(
    r: &mut BlobReader<'a>,
    strings: &'a [&'a str],
) -> Result<Vec<&'a str>, SheetParseError> {
    let count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let name = str_at(strings, r.read_varint()?)?;
        if !PropertyId::is_valid_custom_name(name) {
            return Err(SheetParseError::Intern(DeclInternError::UnknownProperty(
                name.to_owned(),
            )));
        }
        if name.len() > MAX_INTERNED_NAME_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
                InternCapacityError,
            )));
        }
        out.push(name);
    }
    Ok(out)
}

fn read_pool_table(
    r: &mut BlobReader<'_>,
    strings: &[&str],
) -> Result<Vec<StagedBlobPoolEntry>, SheetParseError> {
    let count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let kind = r.read_u8()?;
        let entry = match kind {
            0 => {
                let raw = opt_str_at(strings, r.read_opt_varint()?)?;
                let value = read_css_value(r, strings, 0)?;
                StagedBlobPoolEntry::prepare_css(value, raw)?
            }
            1 => {
                let has_var_or_attr = r.read_bool()?;
                let raw = str_at(strings, r.read_varint()?)?;
                let author_raw = str_at(strings, r.read_varint()?)?;
                let value = read_css_value(r, strings, 0)?;
                StagedBlobPoolEntry::prepare_custom(value, raw, author_raw, has_var_or_attr)?
            }
            _ => return Err(bad("invalid pool entry tag in compiled style blob")),
        };
        out.push(entry);
    }
    Ok(out)
}

fn read_compound_table(
    r: &mut BlobReader<'_>,
    strings: &[&str],
) -> Result<Vec<CompoundSelector>, SheetParseError> {
    let count = r.read_count(MAX_INTERNED_RELATION_COMPOUNDS)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let comp = read_compound_selector(r, strings, 0)?;
        let canonical = try_canonicalize_local_compound(&comp)
            .ok_or_else(|| bad("non-local compound in compiled style blob relation table"))?;
        out.push(canonical);
    }
    Ok(out)
}

fn read_staged_decl(
    r: &mut BlobReader<'_>,
    custom_len: usize,
    pool_entries: &[StagedBlobPoolEntry],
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
        if idx >= custom_len {
            return Err(bad("custom prop index out of range in compiled style blob"));
        }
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
            let ptag = match tag {
                10 => {
                    if entry.is_custom() || !matches!(entry.css_value(), CssValue::Ident(_)) {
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
                    if entry.is_custom() {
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
    strings: &[&str],
    custom_len: usize,
    pool_entries: &[StagedBlobPoolEntry],
    compound_len: usize,
) -> Result<StagedRule, SheetParseError> {
    let flags = r.read_u8()?;
    if (flags & !0x07) != 0 {
        return Err(bad("unknown rule flag bits in compiled style blob"));
    }
    let match_subject_directly = (flags & (1 << 0)) != 0;
    let targets_descendants = (flags & (1 << 1)) != 0;
    let has_desc_filter = (flags & (1 << 2)) != 0;
    let rule_order = u32::try_from(r.read_varint()?)
        .map_err(|_| bad("rule_order overflow in compiled style blob"))?;
    let layer = opt_str_at(strings, r.read_opt_varint()?)?.map(Arc::<str>::from);
    let label = opt_str_at(strings, r.read_opt_varint()?)?.map(str::to_owned);
    let selector = read_selector_list(r, strings, 0)?;
    let descendant_filter = if has_desc_filter {
        let fsel = read_selector_list(r, strings, 0)?;
        let spec_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
        if spec_count != fsel.selectors.len() {
            return Err(bad(
                "descendant_filter specificity length mismatch in compiled style blob",
            ));
        }
        let mut specs = Vec::with_capacity(spec_count);
        for _ in 0..spec_count {
            let id = r.read_u16()?;
            let class = r.read_u16()?;
            let element = r.read_u16()?;
            specs.push(CascadeSpecificity::new(id, class, element));
        }
        Some(Arc::new(DescendantSelectorFilter {
            selector: fsel,
            original_specificities: Arc::from(specs),
        }))
    } else {
        None
    };
    let conditions = read_conditions(r, strings, 0)?;
    let decl_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut decls = Vec::with_capacity(decl_count);
    for _ in 0..decl_count {
        decls.push(read_staged_decl(r, custom_len, pool_entries)?);
    }
    let plan = read_staged_relation_plan(r, compound_len)?;
    Ok(StagedRule {
        match_subject_directly,
        targets_descendants,
        rule_order,
        layer,
        label,
        selector,
        descendant_filter,
        conditions,
        decls,
        plan,
    })
}

fn read_staged_relation_plan(
    r: &mut BlobReader<'_>,
    compound_len: usize,
) -> Result<StagedRelationPlan, SheetParseError> {
    let raw_states = r.read_u64()?;
    if (raw_states & !PseudoStateFlags::ALL_BITS_MASK) != 0 {
        return Err(bad("unknown PseudoStateFlags bits in compiled style blob"));
    }
    let self_states = PseudoStateFlags::from_bits_raw(raw_states);
    let flags = r.read_u8()?;
    if (flags & !0x3f) != 0 {
        return Err(bad(
            "unknown relation plan flag bits in compiled style blob",
        ));
    }
    let axis_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut axes = Vec::with_capacity(axis_count);
    for _ in 0..axis_count {
        let axis = u8_to_relation_axis(r.read_u8()?)
            .ok_or_else(|| bad("invalid relation axis tag in compiled style blob"))?;
        let idx = r.read_varint()?;
        if idx >= compound_len {
            return Err(bad(
                "relation compound index out of range in compiled style blob",
            ));
        }
        axes.push((axis, idx));
    }
    let extra_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut extra_lookup = Vec::with_capacity(extra_count);
    for _ in 0..extra_count {
        let idx = r.read_varint()?;
        if idx >= compound_len {
            return Err(bad(
                "relation lookup index out of range in compiled style blob",
            ));
        }
        extra_lookup.push(idx);
    }
    Ok(StagedRelationPlan {
        self_states,
        has_structural_selectors: (flags & (1 << 0)) != 0,
        has_container_queries: (flags & (1 << 1)) != 0,
        has_sibling_relation_selectors: (flags & (1 << 2)) != 0,
        has_sibling_position_selectors: (flags & (1 << 3)) != 0,
        has_complex_has_selectors: (flags & (1 << 4)) != 0,
        has_filterable_subbranches: (flags & (1 << 5)) != 0,
        axes,
        extra_lookup,
    })
}

fn read_staged_property_rule(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    custom_len: usize,
) -> Result<StagedPropertyRule, SheetParseError> {
    let prop_idx = r.read_varint()?;
    if prop_idx >= custom_len {
        return Err(bad(
            "@property custom prop index out of range in compiled style blob",
        ));
    }
    let syntax = read_property_syntax(r, strings, 0)?;
    let inherits = r.read_bool()?;
    let initial_value = opt_str_at(strings, r.read_opt_varint()?)?.map(str::to_owned);
    if initial_value
        .as_deref()
        .is_some_and(|v| v.len() > super::value::MAX_INTERNED_VALUE_BYTES)
    {
        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
    }
    let conditions = read_conditions(r, strings, 0)?;
    let layer = opt_str_at(strings, r.read_opt_varint()?)?.map(Arc::<str>::from);
    Ok(StagedPropertyRule {
        prop_idx,
        syntax,
        inherits,
        initial_value,
        conditions,
        layer,
    })
}

fn read_property_syntax(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<PropertySyntax, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => Ok(PropertySyntax::Universal),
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
        15 => Ok(PropertySyntax::TransformList),
        16 => Ok(PropertySyntax::Ident(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        17 => {
            let n = r.read_count(256)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_property_syntax(r, strings, next)?);
            }
            Ok(PropertySyntax::Union(items))
        }
        18 => {
            let mult = match r.read_u8()? {
                0 => '+',
                1 => '#',
                _ => return Err(bad("invalid property syntax multiplier tag")),
            };
            let inner = read_property_syntax(r, strings, next)?;
            Ok(PropertySyntax::Multiplier(Box::new(inner), mult))
        }
        _ => Err(bad("invalid property syntax tag in compiled style blob")),
    }
}

fn read_staged_keyframes(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    custom_len: usize,
    pool_entries: &[StagedBlobPoolEntry],
) -> Result<StagedKeyframes, SheetParseError> {
    let name = str_at(strings, r.read_varint()?)?.to_owned();
    if name.trim().is_empty() {
        return Err(bad(
            "`@keyframes` name must be non-empty in compiled style blob",
        ));
    }
    let stop_count = r.read_count(zenui_css::at_rule::MAX_KEYFRAME_STOPS)?;
    let mut stops = Vec::with_capacity(stop_count);
    let mut total_decls = 0usize;
    for _ in 0..stop_count {
        let off_count = r.read_count(zenui_css::at_rule::MAX_KEYFRAME_OFFSETS_PER_STOP)?;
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
        let decl_count = r.read_count(MAX_KEYFRAME_DECLS_PER_RULE)?;
        total_decls = total_decls.saturating_add(decl_count);
        if total_decls > MAX_KEYFRAME_DECLS_PER_RULE {
            return Err(bad("`@keyframes` declaration count exceeds limit"));
        }
        let mut decls = Vec::with_capacity(decl_count);
        for _ in 0..decl_count {
            decls.push(read_staged_decl(r, custom_len, pool_entries)?);
        }
        stops.push(StagedKeyframeStop { offsets_bp, decls });
    }
    let conditions = read_conditions(r, strings, 0)?;
    let layer = opt_str_at(strings, r.read_opt_varint()?)?.map(Arc::<str>::from);
    Ok(StagedKeyframes {
        name,
        stops,
        conditions,
        layer,
    })
}

fn read_viewport_media_deps(
    r: &mut BlobReader<'_>,
    strings: &[&str],
) -> Result<ViewportMediaDeps, SheetParseError> {
    let flags = r.read_u16()?;
    if (flags & !0x03ff) != 0 {
        return Err(bad(
            "unknown ViewportMediaDeps flag bits in compiled style blob",
        ));
    }
    let w_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut width_exprs = Vec::with_capacity(w_count);
    for _ in 0..w_count {
        width_exprs.push(read_css_value(r, strings, 0)?);
    }
    let h_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut height_exprs = Vec::with_capacity(h_count);
    for _ in 0..h_count {
        height_exprs.push(read_css_value(r, strings, 0)?);
    }
    let d_count = r.read_count(MAX_PARSED_RULES_PER_SHEET)?;
    let mut dpr_exprs = Vec::with_capacity(d_count);
    for _ in 0..d_count {
        let kind = r.read_u8()?;
        let val = read_css_value(r, strings, 0)?;
        match kind {
            0 => dpr_exprs.push(MediaDprExpr::Resolution(val)),
            1 => dpr_exprs.push(MediaDprExpr::DevicePixelRatio(val)),
            _ => return Err(bad("invalid MediaDprExpr tag in compiled style blob")),
        }
    }
    Ok(ViewportMediaDeps {
        width_exprs: width_exprs.into_boxed_slice(),
        height_exprs: height_exprs.into_boxed_slice(),
        dpr_exprs: dpr_exprs.into_boxed_slice(),
        has_zero_width_bool: (flags & (1 << 0)) != 0,
        has_zero_height_bool: (flags & (1 << 1)) != 0,
        has_zero_dpr_bool: (flags & (1 << 2)) != 0,
        has_dynamic_width_media: (flags & (1 << 3)) != 0,
        has_dynamic_height_media: (flags & (1 << 4)) != 0,
        has_dynamic_dpr_media: (flags & (1 << 5)) != 0,
        has_orientation_media: (flags & (1 << 6)) != 0,
        has_aspect_ratio_media: (flags & (1 << 7)) != 0,
        affects_doc_rules: (flags & (1 << 8)) != 0,
        affects_keyframes: (flags & (1 << 9)) != 0,
    })
}

fn validate_staged_decl_for_current(
    decl: StagedDecl,
    custom_names: &[&str],
    pool_entries: &[StagedBlobPoolEntry],
    target_ctx: RuleTargetContext,
) -> Result<(), SheetParseError> {
    match decl.prop {
        StagedProp::Custom(idx) => {
            let raw_opt = match decl.val {
                StagedVal::Inline(_) => None,
                StagedVal::Pool(_, pidx) => pool_entries[pidx].raw_var_text(),
            };
            check_custom_decl_raw_for_current(custom_names[idx], raw_opt)?;
        }
        StagedProp::Standard(std_prop) => match decl.val {
            StagedVal::Inline(v) => {
                let css_val = v.to_css_value_cow();
                check_standard_decl_parts_for_current(std_prop, &css_val, None, target_ctx)?;
            }
            StagedVal::Pool(_, pidx) => {
                let entry = &pool_entries[pidx];
                check_standard_decl_parts_for_current(
                    std_prop,
                    entry.css_value(),
                    entry.raw_var_text(),
                    target_ctx,
                )?;
            }
        },
    }
    Ok(())
}

fn validate_staged_sheet_for_current(
    layer_order: &[LayerOrderDecl],
    staged_kfs: &[StagedKeyframes],
    staged_props: &[StagedPropertyRule],
    staged_rules: &[StagedRule],
    custom_names: &[&str],
    pool_entries: &[StagedBlobPoolEntry],
    selector_mode: SelectorCheckMode,
) -> Result<(), SheetParseError> {
    if !layer_order.is_empty() {
        return Err(layer_unsupported_error().into());
    }
    for kf in staged_kfs {
        if !check_supports_syntax_and_active(&kf.conditions)? {
            continue;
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
                    decl,
                    custom_names,
                    pool_entries,
                    RuleTargetContext::INLINE,
                )?;
            }
        }
    }
    for sp in staged_props {
        if !check_supports_syntax_and_active(&sp.conditions)? {
            continue;
        }
        if sp.layer.is_some() {
            return Err(layer_unsupported_error().into());
        }
        for cond in sp.conditions.iter() {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        check_registered_property_parts_for_current(
            custom_names[sp.prop_idx],
            &sp.syntax,
            sp.initial_value.as_deref(),
        )?;
    }
    for sr in staged_rules {
        if !check_supports_syntax_and_active(&sr.conditions)? {
            continue;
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
            validate_staged_decl_for_current(decl, custom_names, pool_entries, target_ctx)?;
        }
    }
    Ok(())
}

fn build_decoded_relation_plan(
    sr: StagedRelationPlan,
    committed_ids: &[super::relation::CompoundId],
    staged_compounds: &[CompoundSelector],
) -> RuleRelationPlan {
    let mut deps = RelationDeps::default();
    deps.self_states = sr.self_states;
    deps.has_structural_selectors = sr.has_structural_selectors;
    deps.has_container_queries = sr.has_container_queries;
    deps.has_sibling_relation_selectors = sr.has_sibling_relation_selectors;
    deps.has_sibling_position_selectors = sr.has_sibling_position_selectors;
    deps.has_complex_has_selectors = sr.has_complex_has_selectors;
    let mut compound_lookup: Option<Box<HashMap<CompoundSelector, super::relation::CompoundId>>> =
        None;
    for &(axis, local_idx) in &sr.axes {
        let cid = committed_ids[local_idx];
        deps.insert_axis(axis, cid);
        compound_lookup
            .get_or_insert_with(|| Box::new(HashMap::new()))
            .entry(staged_compounds[local_idx].clone())
            .or_insert(cid);
    }
    for &local_idx in &sr.extra_lookup {
        let cid = committed_ids[local_idx];
        compound_lookup
            .get_or_insert_with(|| Box::new(HashMap::new()))
            .entry(staged_compounds[local_idx].clone())
            .or_insert(cid);
    }
    RuleRelationPlan::from_parts(deps, sr.has_filterable_subbranches, compound_lookup)
}

#[cfg(test)]
#[path = "blob_tests.rs"]
mod tests;
