//! 编译期样式表（`ZCS1`）与内联声明（`ZCI1`）确定性二进制编码器。
//!
//! 仅在 `blob-encode` feature（由 `zenui-macro` 编译期启用）或单测中编译，
//! 永不进入纯静态运行期应用二进制；产出完全确定性、无指针、零重定位的平坦字节流。

use std::collections::HashMap;

use zenui_css::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, ContainerQueryList, MediaCondition,
    MediaFeature, MediaQuery, MediaQueryList, StyleCondition, StyleFeature, SupportsCondition,
};
use zenui_css::parser::{LayerOrderDecl, RuleCondition};
use zenui_css::selector::{
    AttrMatcher, AttributeSelector, ComplexSelector, CompoundSelector, ElementSelector,
    PseudoClass, PseudoElement, RelativeSelector, SelectorList, SimpleSelector,
};
use zenui_css::value::{CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, Unit};

use super::InlineDecl;
use super::blob_codec::{
    ALL_RELATION_AXES, BLOB_ABI_HASH, BlobWriter, MAGIC_INLINE, MAGIC_SHEET, UNIT_OTHER_TAG,
    attr_case_to_u8, attr_ns_to_u8, calc_const_to_u8, color_space_to_u8, combinator_to_u8,
    compact_unit_to_u8, css_sys_color_to_u8, css_wide_kw_to_u8, hue_method_to_u8, list_sep_to_u8,
    media_type_to_u8, range_op_to_u8, relation_axis_to_u8, sys_color_to_u8, text_dir_to_u8,
    unit_to_tag, wide_kw_to_u8,
};
use super::deps::RuleRelationPlan;
use super::property::{CustomPropId, PropertyId};
use super::relation::{CompoundId, snapshot_compound_by_id};
use super::sheet::{CompiledPropertyRule, CompiledRule, CompiledSheet, PropertySyntax};
use super::value::{CompactColor, Decl, PoolEntrySnapshot, Value, ValuePoolId};
use super::viewport_deps::{MediaDprExpr, ViewportMediaDeps};

struct EncodeTables {
    strings: Vec<String>,
    string_map: HashMap<String, u32>,
    custom_props: Vec<CustomPropId>,
    custom_prop_map: HashMap<CustomPropId, u32>,
    pool_values: Vec<ValuePoolId>,
    pool_value_map: HashMap<ValuePoolId, u32>,
    compounds: Vec<CompoundId>,
    compound_map: HashMap<CompoundId, u32>,
}

impl EncodeTables {
    fn new() -> Self {
        Self {
            strings: Vec::new(),
            string_map: HashMap::new(),
            custom_props: Vec::new(),
            custom_prop_map: HashMap::new(),
            pool_values: Vec::new(),
            pool_value_map: HashMap::new(),
            compounds: Vec::new(),
            compound_map: HashMap::new(),
        }
    }

    fn intern_str(&mut self, s: &str) -> u32 {
        if let Some(&idx) = self.string_map.get(s) {
            return idx;
        }
        let idx = self.strings.len() as u32;
        self.strings.push(s.to_owned());
        self.string_map.insert(s.to_owned(), idx);
        idx
    }

    fn intern_custom_prop(&mut self, id: CustomPropId) -> u32 {
        if let Some(&idx) = self.custom_prop_map.get(&id) {
            return idx;
        }
        let idx = self.custom_props.len() as u32;
        self.custom_props.push(id);
        self.custom_prop_map.insert(id, idx);
        idx
    }

    fn intern_pool_value(&mut self, id: ValuePoolId) -> u32 {
        if let Some(&idx) = self.pool_value_map.get(&id) {
            return idx;
        }
        let idx = self.pool_values.len() as u32;
        self.pool_values.push(id);
        self.pool_value_map.insert(id, idx);
        idx
    }

    fn intern_compound(&mut self, id: CompoundId) -> u32 {
        if let Some(&idx) = self.compound_map.get(&id) {
            return idx;
        }
        let idx = self.compounds.len() as u32;
        self.compounds.push(id);
        self.compound_map.insert(id, idx);
        idx
    }
}

/// 将已编译的 [`CompiledSheet`] 编码为确定性 `ZCS1` 二进制载荷。
pub fn encode_compiled_sheet(sheet: &CompiledSheet) -> Vec<u8> {
    let data = &sheet.data;
    let mut tables = EncodeTables::new();
    let mut body = BlobWriter::new();

    // Section 5: Rules
    body.write_varint(data.rules.len());
    for rule in &data.rules {
        encode_compiled_rule(&mut body, &mut tables, rule);
    }

    // Section 6: Properties, Keyframes, LayerOrder, Hooks, ThemeDefaults
    body.write_varint(data.properties.len());
    for prop in &data.properties {
        encode_property_rule(&mut body, &mut tables, prop);
    }

    body.write_varint(data.keyframes.len());
    for (idx, kf) in data.keyframes.iter().enumerate() {
        let name_idx = tables.intern_str(&kf.name);
        body.write_varint(name_idx as usize);
        body.write_varint(kf.stops.len());
        for stop in &kf.stops {
            body.write_varint(stop.offsets_bp.len());
            for &bp in &stop.offsets_bp {
                body.write_varint(bp as usize);
            }
            body.write_varint(stop.decls.len());
            for &decl in stop.decls.iter() {
                encode_decl(&mut body, &mut tables, decl);
            }
        }
        let conds = data
            .keyframe_conditions
            .get(idx)
            .map_or(&[][..], |c| c.as_ref());
        encode_conditions(&mut body, &mut tables, conds);
        let layer_idx = data
            .keyframe_layers
            .get(idx)
            .and_then(|l| l.as_deref())
            .map(|s| tables.intern_str(s));
        body.write_opt_varint(layer_idx);
    }

    body.write_varint(data.layer_order.len());
    for lo in &data.layer_order {
        encode_layer_order_decl(&mut body, &mut tables, lo);
    }

    body.write_varint(data.hooks.len());
    for hook in &data.hooks {
        let s = tables.intern_str(hook);
        body.write_varint(s as usize);
    }

    let mut sorted_defaults: Vec<(CustomPropId, &str)> = data
        .theme_defaults
        .iter()
        .map(|(cid, val)| (*cid, val.as_ref()))
        .collect();
    sorted_defaults.sort_unstable_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    body.write_varint(sorted_defaults.len());
    for (cid, val) in sorted_defaults {
        let p = tables.intern_custom_prop(cid);
        let s = tables.intern_str(val);
        body.write_varint(p as usize);
        body.write_varint(s as usize);
    }

    // Section 7: Precomputed ViewportMediaDeps
    encode_viewport_media_deps(&mut body, &mut tables, &data.self_viewport_media);
    encode_viewport_media_deps(&mut body, &mut tables, &data.descendant_viewport_media);

    // Section 2..4 encode into buffers (may append to `tables.strings`)
    let mut custom_sec = BlobWriter::new();
    custom_sec.write_varint(tables.custom_props.len());
    let custom_ids = tables.custom_props.clone();
    for cid in custom_ids {
        let s = tables.intern_str(cid.as_str());
        custom_sec.write_varint(s as usize);
    }

    let mut pool_sec = BlobWriter::new();
    pool_sec.write_varint(tables.pool_values.len());
    let pool_ids = tables.pool_values.clone();
    for vid in pool_ids {
        encode_pool_entry(&mut pool_sec, &mut tables, vid);
    }

    let mut comp_sec = BlobWriter::new();
    comp_sec.write_varint(tables.compounds.len());
    let comp_ids = tables.compounds.clone();
    for cid in comp_ids {
        let entry = snapshot_compound_by_id(cid)
            .expect("CompoundId in CompiledSheet must exist in global relation slab");
        encode_compound_selector(&mut comp_sec, &mut tables, &entry.selector);
    }

    // Final assembly: Header + StringTable + CustomProps + PoolValues + Compounds + Body
    let mut out = BlobWriter::new();
    out.write_bytes(&MAGIC_SHEET);
    out.write_u32(BLOB_ABI_HASH);
    let mut flags = 0_u8;
    if data.checked_current {
        flags |= 1 << 0;
    }
    if data.targets_descendants {
        flags |= 1 << 1;
    }
    if data.descendant_has_container_queries {
        flags |= 1 << 2;
    }
    out.write_u8(flags);
    out.write_u8(data.pseudo_element_mask.bits());
    out.write_u8(data.descendant_pseudo_element_mask.bits());

    encode_string_table(&mut out, &tables.strings);
    out.write_bytes(custom_sec.as_slice());
    out.write_bytes(pool_sec.as_slice());
    out.write_bytes(comp_sec.as_slice());
    out.write_bytes(body.as_slice());
    out.into_bytes()
}

/// 将静态 `style="..."` 已校验 [`InlineDecl`] 切片编码为确定性 `ZCI1` 二进制载荷。
pub fn encode_inline_decls(decls: &[InlineDecl]) -> Vec<u8> {
    let mut tables = EncodeTables::new();
    let mut body = BlobWriter::new();
    body.write_varint(decls.len());
    for &inline_decl in decls {
        body.write_bool(inline_decl.is_checked_current());
        encode_decl(&mut body, &mut tables, inline_decl.decl());
    }

    let mut custom_sec = BlobWriter::new();
    custom_sec.write_varint(tables.custom_props.len());
    let custom_ids = tables.custom_props.clone();
    for cid in custom_ids {
        let s = tables.intern_str(cid.as_str());
        custom_sec.write_varint(s as usize);
    }

    let mut pool_sec = BlobWriter::new();
    pool_sec.write_varint(tables.pool_values.len());
    let pool_ids = tables.pool_values.clone();
    for vid in pool_ids {
        encode_pool_entry(&mut pool_sec, &mut tables, vid);
    }

    let mut out = BlobWriter::new();
    out.write_bytes(&MAGIC_INLINE);
    out.write_u32(BLOB_ABI_HASH);
    encode_string_table(&mut out, &tables.strings);
    out.write_bytes(custom_sec.as_slice());
    out.write_bytes(pool_sec.as_slice());
    out.write_bytes(body.as_slice());
    out.into_bytes()
}

fn encode_string_table(out: &mut BlobWriter, strings: &[String]) {
    out.write_varint(strings.len());
    for s in strings {
        out.write_varint(s.len());
        out.write_bytes(s.as_bytes());
    }
}

fn encode_pool_entry(out: &mut BlobWriter, tables: &mut EncodeTables, vid: ValuePoolId) {
    match vid.snapshot_entry() {
        PoolEntrySnapshot::Css { value, raw } => {
            out.write_u8(0);
            let raw_idx = raw.map(|r| tables.intern_str(r));
            out.write_opt_varint(raw_idx);
            encode_css_value(out, tables, value);
        }
        PoolEntrySnapshot::Custom {
            value,
            raw,
            author_raw,
            has_var_or_attr,
        } => {
            out.write_u8(1);
            out.write_bool(has_var_or_attr);
            let raw_idx = tables.intern_str(raw);
            let author_idx = tables.intern_str(author_raw);
            out.write_varint(raw_idx as usize);
            out.write_varint(author_idx as usize);
            encode_css_value(out, tables, value);
        }
    }
}

fn encode_decl(out: &mut BlobWriter, tables: &mut EncodeTables, decl: Decl) {
    let mut header = 0_u8;
    if decl.important {
        header |= 1 << 7;
    }
    match decl.property {
        PropertyId::Standard(std_prop) => {
            out.write_u8(header);
            out.write_u16(std_prop as u16);
        }
        PropertyId::Custom(cid) => {
            header |= 1 << 6;
            out.write_u8(header);
            let local_idx = tables.intern_custom_prop(cid);
            out.write_varint(local_idx as usize);
        }
    }
    match decl.value {
        Value::Empty => out.write_u8(0),
        Value::Wide(kw) => {
            out.write_u8(1);
            out.write_u8(wide_kw_to_u8(kw));
        }
        Value::Number(bits) => {
            out.write_u8(2);
            out.write_u32(bits.to_f32().to_bits());
        }
        Value::Percentage(bits) => {
            out.write_u8(3);
            out.write_u32(bits.to_f32().to_bits());
        }
        Value::Dimension(bits, unit) => {
            out.write_u8(4);
            out.write_u32(bits.to_f32().to_bits());
            out.write_u8(compact_unit_to_u8(unit));
        }
        Value::Color(CompactColor::Srgba(rgba)) => {
            out.write_u8(5);
            out.write_bytes(&rgba);
        }
        Value::Color(CompactColor::Named(id)) => {
            out.write_u8(6);
            out.write_u8(id.raw_index());
        }
        Value::Color(CompactColor::CurrentColor) => out.write_u8(7),
        Value::Color(CompactColor::System(sys)) => {
            out.write_u8(8);
            out.write_u8(sys_color_to_u8(sys));
        }
        Value::Ratio(n, d) => {
            out.write_u8(9);
            out.write_u32(n.to_f32().to_bits());
            out.write_u32(d.to_f32().to_bits());
        }
        Value::Ident(vid) => {
            out.write_u8(10);
            let local = tables.intern_pool_value(vid);
            out.write_varint(local as usize);
        }
        Value::Var(vid) => {
            out.write_u8(11);
            let local = tables.intern_pool_value(vid);
            out.write_varint(local as usize);
        }
        Value::Calc(vid) => {
            out.write_u8(12);
            let local = tables.intern_pool_value(vid);
            out.write_varint(local as usize);
        }
        Value::Complex(vid) => {
            out.write_u8(13);
            let local = tables.intern_pool_value(vid);
            out.write_varint(local as usize);
        }
        Value::CustomRaw(vid) => {
            out.write_u8(14);
            let local = tables.intern_pool_value(vid);
            out.write_varint(local as usize);
        }
    }
}

fn encode_compiled_rule(out: &mut BlobWriter, tables: &mut EncodeTables, rule: &CompiledRule) {
    let mut flags = 0_u8;
    if rule.match_subject_directly {
        flags |= 1 << 0;
    }
    if rule.targets_descendants {
        flags |= 1 << 1;
    }
    if rule.descendant_filter.is_some() {
        flags |= 1 << 2;
    }
    out.write_u8(flags);
    out.write_varint(rule.rule_order as usize);
    let layer_idx = rule.layer.as_deref().map(|s| tables.intern_str(s));
    let label_idx = rule.label.as_deref().map(|s| tables.intern_str(s));
    out.write_opt_varint(layer_idx);
    out.write_opt_varint(label_idx);
    encode_selector_list(out, tables, &rule.selector);
    if let Some(filter) = rule.descendant_filter.as_deref() {
        encode_selector_list(out, tables, &filter.selector);
        out.write_varint(filter.original_specificities.len());
        for spec in filter.original_specificities.iter() {
            out.write_u16(spec.id);
            out.write_u16(spec.class);
            out.write_u16(spec.element);
        }
    }
    encode_conditions(out, tables, &rule.conditions);
    out.write_varint(rule.decls.len());
    for &decl in rule.decls.iter() {
        encode_decl(out, tables, decl);
    }
    encode_relation_plan(out, tables, &rule.plan);
}

fn encode_relation_plan(out: &mut BlobWriter, tables: &mut EncodeTables, plan: &RuleRelationPlan) {
    out.write_u64(plan.deps.self_states.bits());
    let mut flags = 0_u8;
    if plan.deps.has_structural_selectors {
        flags |= 1 << 0;
    }
    if plan.deps.has_container_queries {
        flags |= 1 << 1;
    }
    if plan.deps.has_sibling_relation_selectors {
        flags |= 1 << 2;
    }
    if plan.deps.has_sibling_position_selectors {
        flags |= 1 << 3;
    }
    if plan.deps.has_complex_has_selectors {
        flags |= 1 << 4;
    }
    if plan.has_filterable_subbranches {
        flags |= 1 << 5;
    }
    out.write_u8(flags);

    let mut pairs: Vec<(u8, u32)> = Vec::new();
    for axis in ALL_RELATION_AXES {
        let bits = plan.deps.axis_bits_pub(axis);
        if !bits.is_empty() {
            let axis_tag = relation_axis_to_u8(axis);
            for cid in bits.iter_ones() {
                let local = tables.intern_compound(cid);
                pairs.push((axis_tag, local));
            }
        }
    }
    out.write_varint(pairs.len());
    for (axis_tag, local) in pairs {
        out.write_u8(axis_tag);
        out.write_varint(local as usize);
    }
    let mut extra_ids: Vec<CompoundId> = plan.lookup_compound_ids();
    extra_ids.sort_unstable();
    extra_ids.dedup();
    out.write_varint(extra_ids.len());
    for cid in extra_ids {
        let local = tables.intern_compound(cid);
        out.write_varint(local as usize);
    }
}

fn encode_property_rule(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    rule: &CompiledPropertyRule,
) {
    let prop_local = tables.intern_custom_prop(rule.prop.name);
    out.write_varint(prop_local as usize);
    encode_property_syntax(out, tables, &rule.prop.syntax);
    out.write_bool(rule.prop.inherits);
    let init_idx = rule
        .prop
        .initial_value
        .as_deref()
        .map(|s| tables.intern_str(s));
    out.write_opt_varint(init_idx);
    encode_conditions(out, tables, &rule.conditions);
    let layer_idx = rule.layer.as_deref().map(|s| tables.intern_str(s));
    out.write_opt_varint(layer_idx);
}

fn encode_property_syntax(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    syntax: &PropertySyntax,
) {
    match syntax {
        PropertySyntax::Universal => out.write_u8(0),
        PropertySyntax::Length => out.write_u8(1),
        PropertySyntax::Percentage => out.write_u8(2),
        PropertySyntax::LengthPercentage => out.write_u8(3),
        PropertySyntax::Color => out.write_u8(4),
        PropertySyntax::Number => out.write_u8(5),
        PropertySyntax::Integer => out.write_u8(6),
        PropertySyntax::Angle => out.write_u8(7),
        PropertySyntax::Time => out.write_u8(8),
        PropertySyntax::Resolution => out.write_u8(9),
        PropertySyntax::CustomIdent => out.write_u8(10),
        PropertySyntax::StringVal => out.write_u8(11),
        PropertySyntax::Url => out.write_u8(12),
        PropertySyntax::Image => out.write_u8(13),
        PropertySyntax::TransformFunction => out.write_u8(14),
        PropertySyntax::TransformList => out.write_u8(15),
        PropertySyntax::Ident(s) => {
            out.write_u8(16);
            let idx = tables.intern_str(s);
            out.write_varint(idx as usize);
        }
        PropertySyntax::Union(items) => {
            out.write_u8(17);
            out.write_varint(items.len());
            for item in items {
                encode_property_syntax(out, tables, item);
            }
        }
        PropertySyntax::Multiplier(inner, mult) => {
            out.write_u8(18);
            out.write_u8(if *mult == '+' { 0 } else { 1 });
            encode_property_syntax(out, tables, inner);
        }
    }
}

fn encode_layer_order_decl(out: &mut BlobWriter, tables: &mut EncodeTables, decl: &LayerOrderDecl) {
    let name_idx = tables.intern_str(&decl.name);
    out.write_varint(name_idx as usize);
    encode_conditions(out, tables, &decl.conditions);
}

fn encode_viewport_media_deps(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    deps: &ViewportMediaDeps,
) {
    let mut flags: u16 = 0;
    if deps.has_zero_width_bool {
        flags |= 1 << 0;
    }
    if deps.has_zero_height_bool {
        flags |= 1 << 1;
    }
    if deps.has_zero_dpr_bool {
        flags |= 1 << 2;
    }
    if deps.has_dynamic_width_media {
        flags |= 1 << 3;
    }
    if deps.has_dynamic_height_media {
        flags |= 1 << 4;
    }
    if deps.has_dynamic_dpr_media {
        flags |= 1 << 5;
    }
    if deps.has_orientation_media {
        flags |= 1 << 6;
    }
    if deps.has_aspect_ratio_media {
        flags |= 1 << 7;
    }
    if deps.affects_doc_rules {
        flags |= 1 << 8;
    }
    if deps.affects_keyframes {
        flags |= 1 << 9;
    }
    out.write_u16(flags);
    out.write_varint(deps.width_exprs.len());
    for v in deps.width_exprs.iter() {
        encode_css_value(out, tables, v);
    }
    out.write_varint(deps.height_exprs.len());
    for v in deps.height_exprs.iter() {
        encode_css_value(out, tables, v);
    }
    out.write_varint(deps.dpr_exprs.len());
    for expr in deps.dpr_exprs.iter() {
        match expr {
            MediaDprExpr::Resolution(v) => {
                out.write_u8(0);
                encode_css_value(out, tables, v);
            }
            MediaDprExpr::DevicePixelRatio(v) => {
                out.write_u8(1);
                encode_css_value(out, tables, v);
            }
        }
    }
}

fn encode_conditions(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    conds: &[std::sync::Arc<RuleCondition>],
) {
    out.write_varint(conds.len());
    for cond in conds {
        match cond.as_ref() {
            RuleCondition::Media(list) => {
                out.write_u8(0);
                encode_media_query_list(out, tables, list);
            }
            RuleCondition::Container(list) => {
                out.write_u8(1);
                encode_container_query_list(out, tables, list);
            }
            RuleCondition::Supports(sc) => {
                out.write_u8(2);
                encode_supports_condition(out, tables, sc);
            }
            RuleCondition::StartingStyle => out.write_u8(3),
        }
    }
}

fn encode_media_query_list(out: &mut BlobWriter, tables: &mut EncodeTables, list: &MediaQueryList) {
    out.write_varint(list.queries.len());
    for q in &list.queries {
        encode_media_query(out, tables, q);
    }
}

fn encode_media_query(out: &mut BlobWriter, tables: &mut EncodeTables, q: &MediaQuery) {
    out.write_bool(q.negated);
    match q.media_type {
        None => out.write_u8(0),
        Some(mt) => out.write_u8(media_type_to_u8(mt) + 1),
    }
    out.write_varint(q.features.len());
    for feat in &q.features {
        encode_media_feature(out, tables, feat);
    }
    match &q.condition {
        None => out.write_bool(false),
        Some(cond) => {
            out.write_bool(true);
            encode_media_condition(out, tables, cond);
        }
    }
}

fn encode_media_condition(out: &mut BlobWriter, tables: &mut EncodeTables, cond: &MediaCondition) {
    match cond {
        MediaCondition::Feature(feat) => {
            out.write_u8(0);
            encode_media_feature(out, tables, feat);
        }
        MediaCondition::GeneralEnclosed => out.write_u8(1),
        MediaCondition::Not(inner) => {
            out.write_u8(2);
            encode_media_condition(out, tables, inner);
        }
        MediaCondition::And(items) => {
            out.write_u8(3);
            out.write_varint(items.len());
            for item in items {
                encode_media_condition(out, tables, item);
            }
        }
        MediaCondition::Or(items) => {
            out.write_u8(4);
            out.write_varint(items.len());
            for item in items {
                encode_media_condition(out, tables, item);
            }
        }
    }
}

fn encode_media_feature(out: &mut BlobWriter, tables: &mut EncodeTables, feat: &MediaFeature) {
    match feat {
        MediaFeature::Width { op, value } => {
            out.write_u8(0);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::Height { op, value } => {
            out.write_u8(1);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::AspectRatio { op, value } => {
            out.write_u8(2);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::Resolution { op, value } => {
            out.write_u8(3);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::Color { op, value } => {
            out.write_u8(4);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::Monochrome { op, value } => {
            out.write_u8(5);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::ColorIndex { op, value } => {
            out.write_u8(6);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::DevicePixelRatio { op, value } => {
            out.write_u8(7);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        MediaFeature::Orientation(s) => encode_tagged_str(out, tables, 8, s),
        MediaFeature::PrefersColorScheme(s) => encode_tagged_str(out, tables, 9, s),
        MediaFeature::PrefersReducedMotion(s) => encode_tagged_str(out, tables, 10, s),
        MediaFeature::PrefersContrast(s) => encode_tagged_str(out, tables, 11, s),
        MediaFeature::ForcedColors(s) => encode_tagged_str(out, tables, 12, s),
        MediaFeature::Pointer(s) => encode_tagged_str(out, tables, 13, s),
        MediaFeature::AnyPointer(s) => encode_tagged_str(out, tables, 14, s),
        MediaFeature::Hover(s) => encode_tagged_str(out, tables, 15, s),
        MediaFeature::AnyHover(s) => encode_tagged_str(out, tables, 16, s),
        MediaFeature::Other { name, value } => {
            out.write_u8(17);
            let n = tables.intern_str(name);
            out.write_varint(n as usize);
            match value {
                None => out.write_bool(false),
                Some(v) => {
                    out.write_bool(true);
                    encode_css_value(out, tables, v);
                }
            }
        }
    }
}

fn encode_container_query_list(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    list: &ContainerQueryList,
) {
    out.write_varint(list.queries.len());
    for q in &list.queries {
        encode_container_query(out, tables, q);
    }
}

fn encode_container_query(out: &mut BlobWriter, tables: &mut EncodeTables, q: &ContainerQuery) {
    let name_idx = q.name.as_deref().map(|s| tables.intern_str(s));
    out.write_opt_varint(name_idx);
    out.write_bool(q.negated);
    out.write_varint(q.features.len());
    for feat in &q.features {
        encode_container_feature(out, tables, feat);
    }
    match &q.condition {
        None => out.write_bool(false),
        Some(cond) => {
            out.write_bool(true);
            encode_container_condition(out, tables, cond);
        }
    }
}

fn encode_container_condition(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    cond: &ContainerCondition,
) {
    match cond {
        ContainerCondition::Feature(feat) => {
            out.write_u8(0);
            encode_container_feature(out, tables, feat);
        }
        ContainerCondition::Not(inner) => {
            out.write_u8(1);
            encode_container_condition(out, tables, inner);
        }
        ContainerCondition::And(items) => {
            out.write_u8(2);
            out.write_varint(items.len());
            for item in items {
                encode_container_condition(out, tables, item);
            }
        }
        ContainerCondition::Or(items) => {
            out.write_u8(3);
            out.write_varint(items.len());
            for item in items {
                encode_container_condition(out, tables, item);
            }
        }
    }
}

fn encode_container_feature(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    feat: &ContainerFeature,
) {
    match feat {
        ContainerFeature::InlineSize { op, value } => {
            out.write_u8(0);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        ContainerFeature::BlockSize { op, value } => {
            out.write_u8(1);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        ContainerFeature::Orientation(s) => encode_tagged_str(out, tables, 2, s),
        ContainerFeature::AspectRatio { op, value } => {
            out.write_u8(3);
            out.write_u8(range_op_to_u8(*op));
            encode_css_value(out, tables, value);
        }
        ContainerFeature::Boolean(s) => encode_tagged_str(out, tables, 4, s),
        ContainerFeature::Style(sc) => {
            out.write_u8(5);
            encode_style_condition(out, tables, sc);
        }
        ContainerFeature::Other(s) => encode_tagged_str(out, tables, 6, s),
    }
}

fn encode_style_condition(out: &mut BlobWriter, tables: &mut EncodeTables, sc: &StyleCondition) {
    match sc {
        StyleCondition::Feature(StyleFeature::CustomProp { name, value }) => {
            out.write_u8(0);
            let n = tables.intern_str(name);
            let v = value.as_deref().map(|s| tables.intern_str(s));
            out.write_varint(n as usize);
            out.write_opt_varint(v);
        }
        StyleCondition::Feature(StyleFeature::Unsupported) => out.write_u8(1),
        StyleCondition::Not(inner) => {
            out.write_u8(2);
            encode_style_condition(out, tables, inner);
        }
        StyleCondition::And(items) => {
            out.write_u8(3);
            out.write_varint(items.len());
            for item in items {
                encode_style_condition(out, tables, item);
            }
        }
        StyleCondition::Or(items) => {
            out.write_u8(4);
            out.write_varint(items.len());
            for item in items {
                encode_style_condition(out, tables, item);
            }
        }
    }
}

fn encode_supports_condition(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    sc: &SupportsCondition,
) {
    match sc {
        SupportsCondition::Declaration { property, value } => {
            out.write_u8(0);
            let p = tables.intern_str(property);
            let v = tables.intern_str(value);
            out.write_varint(p as usize);
            out.write_varint(v as usize);
        }
        SupportsCondition::Selector(s) => encode_tagged_str(out, tables, 1, s),
        SupportsCondition::FontTech(s) => encode_tagged_str(out, tables, 2, s),
        SupportsCondition::FontFormat(s) => encode_tagged_str(out, tables, 3, s),
        SupportsCondition::GeneralEnclosed => out.write_u8(4),
        SupportsCondition::Not(inner) => {
            out.write_u8(5);
            encode_supports_condition(out, tables, inner);
        }
        SupportsCondition::And(a, b) => {
            out.write_u8(6);
            encode_supports_condition(out, tables, a);
            encode_supports_condition(out, tables, b);
        }
        SupportsCondition::Or(a, b) => {
            out.write_u8(7);
            encode_supports_condition(out, tables, a);
            encode_supports_condition(out, tables, b);
        }
    }
}

fn encode_selector_list(out: &mut BlobWriter, tables: &mut EncodeTables, list: &SelectorList) {
    out.write_varint(list.selectors.len());
    for complex in &list.selectors {
        encode_complex_selector(out, tables, complex);
    }
}

fn encode_complex_selector(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    complex: &ComplexSelector,
) {
    encode_compound_selector(out, tables, &complex.head);
    out.write_varint(complex.tail.len());
    for (comb, comp) in &complex.tail {
        out.write_u8(combinator_to_u8(*comb));
        encode_compound_selector(out, tables, comp);
    }
}

fn encode_compound_selector(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    comp: &CompoundSelector,
) {
    match &comp.element {
        None => out.write_u8(0),
        Some(ElementSelector::Universal) => out.write_u8(1),
        Some(ElementSelector::Tag(t)) => encode_tagged_str(out, tables, 2, t),
        Some(ElementSelector::AnyNamespaceUniversal) => out.write_u8(3),
        Some(ElementSelector::AnyNamespaceTag(t)) => encode_tagged_str(out, tables, 4, t),
        Some(ElementSelector::NoNamespaceUniversal) => out.write_u8(5),
        Some(ElementSelector::NoNamespaceTag(t)) => encode_tagged_str(out, tables, 6, t),
    }
    out.write_varint(comp.simples.len());
    for simple in &comp.simples {
        encode_simple_selector(out, tables, simple);
    }
    match &comp.pseudo_element {
        None => out.write_bool(false),
        Some(pe) => {
            out.write_bool(true);
            encode_pseudo_element(out, tables, pe);
        }
    }
}

fn encode_simple_selector(
    out: &mut BlobWriter,
    tables: &mut EncodeTables,
    simple: &SimpleSelector,
) {
    match simple {
        SimpleSelector::Nesting => out.write_u8(0),
        SimpleSelector::Class(c) => encode_tagged_str(out, tables, 1, c),
        SimpleSelector::Id(id) => encode_tagged_str(out, tables, 2, id),
        SimpleSelector::Attribute(attr) => {
            out.write_u8(3);
            encode_attr_selector(out, tables, attr);
        }
        SimpleSelector::PseudoClass(pc) => {
            out.write_u8(4);
            encode_pseudo_class(out, tables, pc);
        }
    }
}

fn encode_attr_selector(out: &mut BlobWriter, tables: &mut EncodeTables, attr: &AttributeSelector) {
    out.write_u8(attr_ns_to_u8(attr.namespace));
    out.write_u8(attr_case_to_u8(attr.case_sensitivity));
    let n = tables.intern_str(&attr.name);
    out.write_varint(n as usize);
    match &attr.matcher {
        None => out.write_u8(0),
        Some(AttrMatcher::Exact(v)) => encode_tagged_str(out, tables, 1, v),
        Some(AttrMatcher::Includes(v)) => encode_tagged_str(out, tables, 2, v),
        Some(AttrMatcher::Prefix(v)) => encode_tagged_str(out, tables, 3, v),
        Some(AttrMatcher::Suffix(v)) => encode_tagged_str(out, tables, 4, v),
        Some(AttrMatcher::Substring(v)) => encode_tagged_str(out, tables, 5, v),
        Some(AttrMatcher::DashMatch(v)) => encode_tagged_str(out, tables, 6, v),
    }
}

fn encode_pseudo_class(out: &mut BlobWriter, tables: &mut EncodeTables, pc: &PseudoClass) {
    match pc {
        PseudoClass::Hover => out.write_u8(0),
        PseudoClass::Focus => out.write_u8(1),
        PseudoClass::FocusVisible => out.write_u8(2),
        PseudoClass::FocusWithin => out.write_u8(3),
        PseudoClass::Active => out.write_u8(4),
        PseudoClass::Disabled => out.write_u8(5),
        PseudoClass::Enabled => out.write_u8(6),
        PseudoClass::Checked => out.write_u8(7),
        PseudoClass::Indeterminate => out.write_u8(8),
        PseudoClass::PlaceholderShown => out.write_u8(9),
        PseudoClass::Autofill => out.write_u8(10),
        PseudoClass::Optional => out.write_u8(11),
        PseudoClass::Required => out.write_u8(12),
        PseudoClass::Valid => out.write_u8(13),
        PseudoClass::Invalid => out.write_u8(14),
        PseudoClass::UserValid => out.write_u8(15),
        PseudoClass::UserInvalid => out.write_u8(16),
        PseudoClass::InRange => out.write_u8(17),
        PseudoClass::OutOfRange => out.write_u8(18),
        PseudoClass::ReadOnly => out.write_u8(19),
        PseudoClass::ReadWrite => out.write_u8(20),
        PseudoClass::Empty => out.write_u8(21),
        PseudoClass::Target => out.write_u8(22),
        PseudoClass::AnyLink => out.write_u8(23),
        PseudoClass::Link => out.write_u8(24),
        PseudoClass::Visited => out.write_u8(25),
        PseudoClass::Inert => out.write_u8(26),
        PseudoClass::Open => out.write_u8(27),
        PseudoClass::PopoverOpen => out.write_u8(28),
        PseudoClass::Defined => out.write_u8(29),
        PseudoClass::Modal => out.write_u8(30),
        PseudoClass::Fullscreen => out.write_u8(31),
        PseudoClass::Vendor(s) => encode_tagged_str(out, tables, 32, s),
        PseudoClass::Default => out.write_u8(33),
        PseudoClass::Scope => out.write_u8(34),
        PseudoClass::Root => out.write_u8(35),
        PseudoClass::Host => out.write_u8(36),
        PseudoClass::FirstChild => out.write_u8(37),
        PseudoClass::LastChild => out.write_u8(38),
        PseudoClass::OnlyChild => out.write_u8(39),
        PseudoClass::FirstOfType => out.write_u8(40),
        PseudoClass::LastOfType => out.write_u8(41),
        PseudoClass::OnlyOfType => out.write_u8(42),
        PseudoClass::NthChild(ab) => {
            out.write_u8(43);
            out.write_i32(ab.a);
            out.write_i32(ab.b);
        }
        PseudoClass::NthChildOf(ab, list) => {
            out.write_u8(44);
            out.write_i32(ab.a);
            out.write_i32(ab.b);
            encode_complex_list(out, tables, list);
        }
        PseudoClass::NthLastChild(ab) => {
            out.write_u8(45);
            out.write_i32(ab.a);
            out.write_i32(ab.b);
        }
        PseudoClass::NthLastChildOf(ab, list) => {
            out.write_u8(46);
            out.write_i32(ab.a);
            out.write_i32(ab.b);
            encode_complex_list(out, tables, list);
        }
        PseudoClass::NthOfType(ab) => {
            out.write_u8(47);
            out.write_i32(ab.a);
            out.write_i32(ab.b);
        }
        PseudoClass::NthLastOfType(ab) => {
            out.write_u8(48);
            out.write_i32(ab.a);
            out.write_i32(ab.b);
        }
        PseudoClass::Dir(dir) => {
            out.write_u8(49);
            out.write_u8(text_dir_to_u8(*dir));
        }
        PseudoClass::Lang(langs) => {
            out.write_u8(50);
            out.write_varint(langs.len());
            for l in langs {
                let idx = tables.intern_str(l);
                out.write_varint(idx as usize);
            }
        }
        PseudoClass::Not(list) => {
            out.write_u8(51);
            encode_complex_list(out, tables, list);
        }
        PseudoClass::Is(list) => {
            out.write_u8(52);
            encode_complex_list(out, tables, list);
        }
        PseudoClass::Where(list) => {
            out.write_u8(53);
            encode_complex_list(out, tables, list);
        }
        PseudoClass::Has(rels) => {
            out.write_u8(54);
            out.write_varint(rels.len());
            for RelativeSelector { leading, selector } in rels {
                match leading {
                    None => out.write_u8(0),
                    Some(c) => out.write_u8(combinator_to_u8(*c) + 1),
                }
                encode_complex_selector(out, tables, selector);
            }
        }
        PseudoClass::HostSelector(inner) => {
            out.write_u8(55);
            encode_compound_selector(out, tables, inner);
        }
        PseudoClass::HostContext(inner) => {
            out.write_u8(56);
            encode_compound_selector(out, tables, inner);
        }
    }
}

fn encode_complex_list(out: &mut BlobWriter, tables: &mut EncodeTables, list: &[ComplexSelector]) {
    out.write_varint(list.len());
    for item in list {
        encode_complex_selector(out, tables, item);
    }
}

fn encode_pseudo_element(out: &mut BlobWriter, tables: &mut EncodeTables, pe: &PseudoElement) {
    match pe {
        PseudoElement::Before => out.write_u8(0),
        PseudoElement::After => out.write_u8(1),
        PseudoElement::Placeholder => out.write_u8(2),
        PseudoElement::Selection => out.write_u8(3),
        PseudoElement::Other(s) => encode_tagged_str(out, tables, 4, s),
        PseudoElement::Slotted(inner) => {
            out.write_u8(5);
            encode_compound_selector(out, tables, inner);
        }
        PseudoElement::Chained(a, b) => {
            out.write_u8(6);
            encode_pseudo_element(out, tables, a);
            encode_pseudo_element(out, tables, b);
        }
    }
}

fn encode_unit(out: &mut BlobWriter, tables: &mut EncodeTables, unit: &Unit) {
    match unit_to_tag(unit) {
        Some(tag) => out.write_u8(tag),
        None => {
            out.write_u8(UNIT_OTHER_TAG);
            let idx = tables.intern_str(unit.as_str());
            out.write_varint(idx as usize);
        }
    }
}

fn encode_css_value(out: &mut BlobWriter, tables: &mut EncodeTables, val: &CssValue) {
    match val {
        CssValue::Empty => out.write_u8(0),
        CssValue::Wide(kw) => {
            out.write_u8(1);
            out.write_u8(css_wide_kw_to_u8(*kw));
        }
        CssValue::Ident(s) => encode_tagged_str(out, tables, 2, s),
        CssValue::String(s) => encode_tagged_str(out, tables, 3, s),
        CssValue::Number(v) => {
            out.write_u8(4);
            out.write_f64(*v);
        }
        CssValue::Percentage(v) => {
            out.write_u8(5);
            out.write_f64(*v);
        }
        CssValue::Dimension { value, unit } => {
            out.write_u8(6);
            out.write_f64(*value);
            encode_unit(out, tables, unit);
        }
        CssValue::Color(c) => {
            out.write_u8(7);
            encode_css_color(out, tables, c);
        }
        CssValue::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            out.write_u8(8);
            let n = tables.intern_str(name);
            out.write_varint(n as usize);
            encode_opt_css_value(out, tables, fallback.as_deref());
            let raw_idx = fallback_raw.as_deref().map(|s| tables.intern_str(s));
            out.write_opt_varint(raw_idx);
        }
        CssValue::Calc(expr) => {
            out.write_u8(9);
            encode_calc_expr(out, tables, expr);
        }
        CssValue::Ratio {
            numerator,
            denominator,
        } => {
            out.write_u8(10);
            out.write_f64(*numerator);
            out.write_f64(*denominator);
        }
        CssValue::Function { name, args } => {
            out.write_u8(11);
            let n = tables.intern_str(name);
            out.write_varint(n as usize);
            out.write_varint(args.len());
            for a in args {
                encode_css_value(out, tables, a);
            }
        }
        CssValue::List { separator, items } => {
            out.write_u8(12);
            out.write_u8(list_sep_to_u8(*separator));
            out.write_varint(items.len());
            for item in items {
                encode_css_value(out, tables, item);
            }
        }
        CssValue::Delim(ch) => {
            out.write_u8(13);
            out.write_u32(*ch as u32);
        }
        CssValue::Hash(h) => encode_tagged_str(out, tables, 14, h),
        CssValue::ParenBlock(inner) => {
            out.write_u8(15);
            encode_css_value(out, tables, inner);
        }
        CssValue::BracketBlock(inner) => {
            out.write_u8(16);
            encode_css_value(out, tables, inner);
        }
        CssValue::RawTokens(raw) => encode_tagged_str(out, tables, 17, raw),
    }
}

fn encode_opt_css_value(out: &mut BlobWriter, tables: &mut EncodeTables, val: Option<&CssValue>) {
    match val {
        None => out.write_bool(false),
        Some(v) => {
            out.write_bool(true);
            encode_css_value(out, tables, v);
        }
    }
}

fn encode_css_color(out: &mut BlobWriter, tables: &mut EncodeTables, color: &CssColor) {
    match color {
        CssColor::Hex(rgba) => {
            out.write_u8(0);
            out.write_bytes(rgba);
        }
        CssColor::Named { name, raw, .. } => {
            out.write_u8(1);
            let idx = zenui_css::value::lookup_named_color_index(name)
                .expect("CssColor::Named must carry canonical named color");
            out.write_u8(idx);
            let raw_idx = raw.as_deref().map(|s| tables.intern_str(s));
            out.write_opt_varint(raw_idx);
        }
        CssColor::CurrentColor(raw) => {
            out.write_u8(2);
            let raw_idx = raw.as_deref().map(|s| tables.intern_str(s));
            out.write_opt_varint(raw_idx);
        }
        CssColor::System { color, raw } => {
            out.write_u8(3);
            out.write_u8(css_sys_color_to_u8(*color));
            let raw_idx = raw.as_deref().map(|s| tables.intern_str(s));
            out.write_opt_varint(raw_idx);
        }
        CssColor::WebkitLink { active, raw } => {
            out.write_u8(4);
            out.write_bool(*active);
            let raw_idx = raw.as_deref().map(|s| tables.intern_str(s));
            out.write_opt_varint(raw_idx);
        }
        CssColor::Rgb { r, g, b, alpha } => {
            out.write_u8(5);
            encode_css_value(out, tables, r);
            encode_css_value(out, tables, g);
            encode_css_value(out, tables, b);
            encode_opt_css_value(out, tables, alpha.as_deref());
        }
        CssColor::Hsl {
            h,
            s,
            l,
            alpha,
            legacy_comma,
        } => {
            out.write_u8(6);
            out.write_bool(*legacy_comma);
            encode_css_value(out, tables, h);
            encode_css_value(out, tables, s);
            encode_css_value(out, tables, l);
            encode_opt_css_value(out, tables, alpha.as_deref());
        }
        CssColor::Oklch { l, c, h, alpha } => {
            out.write_u8(7);
            encode_css_value(out, tables, l);
            encode_css_value(out, tables, c);
            encode_css_value(out, tables, h);
            encode_opt_css_value(out, tables, alpha.as_deref());
        }
        CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        } => {
            out.write_u8(8);
            out.write_u8(color_space_to_u8(*space));
            match hue_method {
                None => out.write_u8(0),
                Some(hm) => out.write_u8(hue_method_to_u8(*hm) + 1),
            }
            encode_color_mix_stop(out, tables, left);
            encode_color_mix_stop(out, tables, right);
        }
    }
}

fn encode_color_mix_stop(out: &mut BlobWriter, tables: &mut EncodeTables, stop: &ColorMixStop) {
    encode_css_value(out, tables, &stop.color);
    encode_opt_css_value(out, tables, stop.percentage.as_ref());
}

fn encode_calc_expr(out: &mut BlobWriter, tables: &mut EncodeTables, expr: &CalcExpr) {
    match expr {
        CalcExpr::Number(v) => {
            out.write_u8(0);
            out.write_f64(*v);
        }
        CalcExpr::Const(c) => {
            out.write_u8(1);
            out.write_u8(calc_const_to_u8(*c));
        }
        CalcExpr::Percentage(v) => {
            out.write_u8(2);
            out.write_f64(*v);
        }
        CalcExpr::Dimension { value, unit } => {
            out.write_u8(3);
            out.write_f64(*value);
            encode_unit(out, tables, unit);
        }
        CalcExpr::SizeKeyword => out.write_u8(4),
        CalcExpr::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            out.write_u8(5);
            let n = tables.intern_str(name);
            out.write_varint(n as usize);
            encode_opt_css_value(out, tables, fallback.as_deref());
            let raw_idx = fallback_raw.as_deref().map(|s| tables.intern_str(s));
            out.write_opt_varint(raw_idx);
        }
        CalcExpr::Neg(a) => {
            out.write_u8(6);
            encode_calc_expr(out, tables, a);
        }
        CalcExpr::Add(a, b) => {
            out.write_u8(7);
            encode_calc_expr(out, tables, a);
            encode_calc_expr(out, tables, b);
        }
        CalcExpr::Sub(a, b) => {
            out.write_u8(8);
            encode_calc_expr(out, tables, a);
            encode_calc_expr(out, tables, b);
        }
        CalcExpr::Mul(a, b) => {
            out.write_u8(9);
            encode_calc_expr(out, tables, a);
            encode_calc_expr(out, tables, b);
        }
        CalcExpr::Div(a, b) => {
            out.write_u8(10);
            encode_calc_expr(out, tables, a);
            encode_calc_expr(out, tables, b);
        }
        CalcExpr::Min(items) => {
            out.write_u8(11);
            out.write_varint(items.len());
            for item in items {
                encode_calc_expr(out, tables, item);
            }
        }
        CalcExpr::Max(items) => {
            out.write_u8(12);
            out.write_varint(items.len());
            for item in items {
                encode_calc_expr(out, tables, item);
            }
        }
        CalcExpr::Clamp(a, b, c) => {
            out.write_u8(13);
            encode_calc_expr(out, tables, a);
            encode_calc_expr(out, tables, b);
            encode_calc_expr(out, tables, c);
        }
        CalcExpr::MathFn { name, args } => {
            out.write_u8(14);
            let n = tables.intern_str(name);
            out.write_varint(n as usize);
            out.write_varint(args.len());
            for arg in args {
                match arg {
                    CalcMathArg::Keyword(kw) => encode_tagged_str(out, tables, 0, kw),
                    CalcMathArg::Expr(e) => {
                        out.write_u8(1);
                        encode_calc_expr(out, tables, e);
                    }
                }
            }
        }
    }
}

fn encode_tagged_str(out: &mut BlobWriter, tables: &mut EncodeTables, tag: u8, s: &str) {
    out.write_u8(tag);
    let idx = tables.intern_str(s);
    out.write_varint(idx as usize);
}
