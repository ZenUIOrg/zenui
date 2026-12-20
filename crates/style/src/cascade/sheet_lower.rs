//! 结构化前端下沉规则与 `@property` 注册入口。
//!
//! 隔离选择器、外层 at-rule 列表与单条 `(property, value, important)` 声明的解析边界，
//! 避免字符串拼接重解析导致的注释隐藏花括号注入与整批中止，同时向调用方返回实际存活声明索引。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use zenui_css::at_rule::{
    ANON_LAYER_BUDGET_BYTES, MAX_KEYFRAME_DECLS_PER_RULE, MAX_LAYER_NAME_BYTES,
    MAX_PARSED_RULES_PER_SHEET, parse_container_query_list, parse_media_query_list,
    parse_media_query_list_full_cascade, parse_supports_condition,
};
use zenui_css::parser::{
    LayerOrderDecl, MAX_BLOCK_DEPTH, ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition,
    desugar_top_level_selector, is_hard_resource_limit_error,
    parse_property_descriptors_full_cascade, parse_property_descriptors_strict,
    parse_single_layer_name, parse_single_lowered_declaration,
    parse_single_lowered_declaration_strict,
};
use zenui_css::selector::{
    SelectorList, SelectorProfile, parse_selector_list, parse_selector_list_unforgiving,
};
use zenui_css::value::CssValue;

use super::super::CapabilityStatus;
use super::super::capability::SelectorCheckMode;
use super::super::decl_validate::is_valid_full_cascade_decl;
use super::super::deps::{PreparedRuleRelationPlan, StagedRelationCompounds};
use super::super::property::{CustomPropId, PropertyId, StandardProperty};
use super::super::value::{Decl, DeclInternError, PreparedDecl};
use super::{
    BuilderLayerSeen, CapabilityError, CapabilityMatrix, CapabilityProfile, CompiledPropertyRule,
    CompiledRule, CompiledSheet, CompiledSheetData, KeyframeStopDef, KeyframesDef,
    PreparedPropertyRule, RegisteredProperty, SheetBuilder, SheetParseError, prepare_property_rule,
    qualify_builder_anon_layer,
};

#[derive(Debug)]
struct StagedStyleRule {
    primary_order: u32,
    seq: u32,
    selector: SelectorList,
    conditions: Arc<[Arc<RuleCondition>]>,
    decl_start: usize,
    decl_len: usize,
    layer: Option<Arc<str>>,
    label: Option<String>,
    prepared_plan: PreparedRuleRelationPlan,
}

struct StagedPropertyRule {
    prop_idx: usize,
    prep: PreparedPropertyRule,
    conditions: Arc<[Arc<RuleCondition>]>,
    layer: Option<Arc<str>>,
}

#[derive(Debug)]
struct StagedKeyframeStop {
    offsets_bp: Vec<u32>,
    decl_start: usize,
    decl_len: usize,
}

#[derive(Debug)]
struct StagedKeyframesRule {
    name: String,
    stops: Vec<StagedKeyframeStop>,
    conditions: Arc<[Arc<RuleCondition>]>,
    layer: Option<Arc<str>>,
}

impl SheetBuilder {
    /// 两阶段事务性吸收整张已解析样式表：先校验全部层、规则、`@property`、`@keyframes` 与声明上限，
    /// 再一次性原子提交全局驻留表与构造器状态，保证任一错误发生时既不泄漏全局驻留条目也不半截修改 `self`。
    pub(super) fn ingest_parsed_sheet(
        &mut self,
        parsed: ParsedSheet,
        explicit_order: Option<u32>,
        label: Option<&str>,
    ) -> Result<(), SheetParseError> {
        let max_rules = MAX_PARSED_RULES_PER_SHEET;
        let batch_id = self.anon_batch_seq;

        let mut staged_layer_order: Vec<LayerOrderDecl> = Vec::new();
        let mut staged_layer_seen: HashMap<String, BuilderLayerSeen> = HashMap::new();
        for decl in parsed.layer_decls {
            let qualified = qualify_builder_anon_layer(&decl.name, batch_id);
            let existing = self.layer_order_seen.get(&qualified);
            let staged = staged_layer_seen.entry(qualified.clone()).or_default();
            if existing.is_some_and(|e| e.unconditional) || staged.unconditional {
                continue;
            }
            if decl.conditions.is_empty() {
                staged.unconditional = true;
            } else {
                let ptr = Arc::as_ptr(&decl.conditions) as *const () as usize;
                if existing.is_some_and(|e| e.cond_slice_ptrs.contains(&ptr))
                    || !staged.cond_slice_ptrs.insert(ptr)
                {
                    continue;
                }
            }
            if self
                .layer_order
                .len()
                .saturating_add(staged_layer_order.len())
                >= max_rules
            {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@layer` declaration count ({max_rules})"
                )));
            }
            staged_layer_order.push(LayerOrderDecl {
                name: qualified,
                conditions: decl.conditions,
            });
        }

        let mut qual_layer_cache: HashMap<String, Arc<str>> = HashMap::new();
        let mut qualify_shared_layer = |layer: Arc<str>| -> Arc<str> {
            if !layer.contains("(anonymous#") {
                return layer;
            }
            if let Some(cached) = qual_layer_cache.get(layer.as_ref()) {
                return Arc::clone(cached);
            }
            let qualified: Arc<str> = Arc::from(qualify_builder_anon_layer(&layer, batch_id));
            qual_layer_cache.insert(layer.to_string(), Arc::clone(&qualified));
            qualified
        };

        let mut next_auto_order = self.next_auto_order;
        let mut next_insertion_seq = self.next_insertion_seq;
        let mut all_prepared_decls: Vec<PreparedDecl> = Vec::new();
        let mut all_prop_names: Vec<String> = Vec::new();
        let mut staged_rules: Vec<StagedStyleRule> = Vec::new();
        let mut staged_props: Vec<StagedPropertyRule> = Vec::new();
        let mut staged_keyframes: Vec<StagedKeyframesRule> = Vec::new();
        let saved_relations = self.staged_relations.checkpoint();

        let staged_batch = (|| -> Result<_, SheetParseError> {
            for rule in parsed.rules {
                match rule {
                    ParsedRule::Style {
                        selector,
                        declarations,
                        conditions,
                        layer,
                    } => {
                        let decl_start = all_prepared_decls.len();
                        self.prepare_declarations_into(&declarations, &mut all_prepared_decls)?;
                        let decl_len = all_prepared_decls.len() - decl_start;
                        if decl_len == 0 {
                            continue;
                        }
                        let primary_order = match explicit_order {
                            Some(base) => {
                                next_auto_order = next_auto_order.max(base.saturating_add(1));
                                base
                            }
                            None => {
                                let assigned = next_auto_order;
                                next_auto_order = next_auto_order.saturating_add(1);
                                assigned
                            }
                        };
                        let seq = next_insertion_seq;
                        next_insertion_seq = next_insertion_seq.saturating_add(1);
                        if self.pending_rules.len().saturating_add(staged_rules.len()) >= max_rules
                        {
                            return Err(SheetParseError::Parse(format!(
                                "stylesheet exceeds maximum rule count ({max_rules})"
                            )));
                        }
                        let prepared_plan =
                            self.staged_relations
                                .stage_rule(&selector, &conditions, false)?;
                        staged_rules.push(StagedStyleRule {
                            primary_order,
                            seq,
                            selector,
                            conditions,
                            decl_start,
                            decl_len,
                            layer: layer.map(&mut qualify_shared_layer),
                            label: label.map(str::to_owned),
                            prepared_plan,
                        });
                    }
                    ParsedRule::Property {
                        rule,
                        conditions,
                        layer,
                    } => {
                        if let Some(prep) =
                            prepare_property_rule(&rule, self.ignore_unknown_standard_props, true)?
                        {
                            if self.properties.len().saturating_add(staged_props.len()) >= max_rules
                            {
                                return Err(SheetParseError::Parse(format!(
                                    "stylesheet exceeds maximum `@property` count ({max_rules})"
                                )));
                            }
                            let prop_idx = all_prop_names.len();
                            all_prop_names.push(prep.name.clone());
                            staged_props.push(StagedPropertyRule {
                                prop_idx,
                                prep,
                                conditions,
                                layer: layer.map(&mut qualify_shared_layer),
                            });
                        }
                    }
                    ParsedRule::Keyframes {
                        rule,
                        conditions,
                        layer,
                    } => {
                        let mut stops = Vec::with_capacity(rule.stops.len());
                        let mut total_kf_decls = 0usize;
                        for stop in &rule.stops {
                            let decl_start = all_prepared_decls.len();
                            for (property, raw_value, value) in &stop.declarations {
                                self.prepare_decl_parts_into(
                                    property,
                                    value,
                                    raw_value,
                                    false,
                                    &mut all_prepared_decls,
                                )?;
                            }
                            let decl_len = all_prepared_decls.len() - decl_start;
                            total_kf_decls = total_kf_decls.saturating_add(decl_len);
                            if total_kf_decls > MAX_KEYFRAME_DECLS_PER_RULE {
                                return Err(SheetParseError::Parse(format!(
                                    "`@keyframes` exceeds maximum total declaration count ({MAX_KEYFRAME_DECLS_PER_RULE})"
                                )));
                            }
                            let offsets_bp: Vec<u32> = stop
                                .offsets
                                .iter()
                                .map(|&offset| {
                                    (offset * 10_000.0).round().clamp(0.0, 1_000_000.0) as u32
                                })
                                .collect();
                            stops.push(StagedKeyframeStop {
                                offsets_bp,
                                decl_start,
                                decl_len,
                            });
                        }
                        if self.keyframes.len().saturating_add(staged_keyframes.len()) >= max_rules
                        {
                            return Err(SheetParseError::Parse(format!(
                                "stylesheet exceeds maximum `@keyframes` count ({max_rules})"
                            )));
                        }
                        staged_keyframes.push(StagedKeyframesRule {
                            name: rule.name,
                            stops,
                            conditions,
                            layer: layer.map(&mut qualify_shared_layer),
                        });
                    }
                }
            }

            let prop_name_refs: Vec<&str> = all_prop_names.iter().map(String::as_str).collect();
            let new_compounds = &self.staged_relations.as_slice()[saved_relations..];
            Decl::commit_prepared_sheet_batch(all_prepared_decls, &prop_name_refs, new_compounds)
        })();

        let (committed_decls, committed_prop_ids, new_compound_ids) = match staged_batch {
            Ok(committed) => committed,
            Err(err) => {
                self.staged_relations.rollback(saved_relations);
                return Err(err);
            }
        };

        // 以下阶段全部不可失败，安全写入构造器状态。
        self.committed_relation_ids.extend(new_compound_ids);
        debug_assert_eq!(
            self.committed_relation_ids.len(),
            self.staged_relations.as_slice().len()
        );
        if staged_layer_order
            .iter()
            .any(|decl| decl.name.contains("(anonymous#"))
        {
            self.anon_batch_seq = self.anon_batch_seq.saturating_add(1);
        }
        self.next_auto_order = next_auto_order;
        self.next_insertion_seq = next_insertion_seq;
        for decl in staged_layer_order {
            let seen = self.layer_order_seen.entry(decl.name.clone()).or_default();
            if decl.conditions.is_empty() {
                seen.unconditional = true;
            } else {
                let ptr = Arc::as_ptr(&decl.conditions) as *const () as usize;
                seen.cond_slice_ptrs.insert(ptr);
            }
            self.layer_order.push(decl);
        }
        for hook in parsed.hooks {
            if self.hooks_seen.insert(hook.clone()) {
                self.hooks.push(hook);
            }
        }
        for staged in staged_rules {
            let decls = &committed_decls[staged.decl_start..staged.decl_start + staged.decl_len];
            let plan = staged.prepared_plan.commit(
                &self.committed_relation_ids,
                self.staged_relations.as_slice(),
            );
            self.pending_rules.push((
                staged.primary_order,
                staged.seq,
                CompiledRule {
                    selector: staged.selector,
                    conditions: staged.conditions,
                    decls: Arc::from(decls),
                    rule_order: staged.primary_order,
                    layer: staged.layer,
                    label: staged.label,
                    match_subject_directly: false,
                    targets_descendants: false,
                    descendant_filter: None,
                    plan,
                },
            ));
        }
        for staged in staged_props {
            let prop_id = committed_prop_ids[staged.prop_idx];
            self.latest_unlayered_prop_slot.remove(&prop_id);
            self.properties.push(CompiledPropertyRule {
                prop: RegisteredProperty {
                    name: prop_id,
                    syntax: staged.prep.syntax,
                    inherits: staged.prep.inherits,
                    initial_value: staged.prep.initial_value,
                },
                conditions: staged.conditions,
                layer: staged.layer,
            });
        }
        for staged in staged_keyframes {
            let stops = staged
                .stops
                .into_iter()
                .map(|stop| KeyframeStopDef {
                    offsets_bp: stop.offsets_bp,
                    decls: Arc::from(
                        &committed_decls[stop.decl_start..stop.decl_start + stop.decl_len],
                    ),
                })
                .collect();
            self.keyframes.push(KeyframesDef {
                name: staged.name,
                stops,
            });
            self.keyframe_conditions.push(staged.conditions);
            self.keyframe_layers.push(staged.layer);
        }
        Ok(())
    }

    fn prepare_declarations_into(
        &self,
        parsed: &[ParsedDeclaration],
        out: &mut Vec<PreparedDecl>,
    ) -> Result<(), SheetParseError> {
        for decl in parsed {
            self.prepare_decl_parts_into(
                &decl.property,
                &decl.value,
                &decl.raw_value,
                decl.important,
                out,
            )?;
        }
        Ok(())
    }

    fn prepare_decl_parts_into(
        &self,
        property: &str,
        value: &CssValue,
        raw_value: &str,
        important: bool,
        out: &mut Vec<PreparedDecl>,
    ) -> Result<bool, SheetParseError> {
        prepare_decl_parts_checked_into(
            self.ignore_unknown_standard_props,
            true,
            property,
            value,
            raw_value,
            important,
            out,
        )
    }

    /// 结构化追加一条由前端下沉的样式规则，返回实际通过校验并写入样式表的声明索引列表。
    ///
    /// 与把原始文本拼回 CSS 字符串再重解析不同，本方法分别解析 `selector`、每层 `at_rules`
    /// 以及每条 `(property, value, important)` 声明：
    /// - 任一声明含注释隐藏的 `}` / `{`、顶层 `;` 或语法错误时仅丢弃该声明，绝不注入额外规则
    ///   或中止同批其余候选；
    /// - 若整条规则无存活声明，返回 `Ok(Vec::new())` 且不占规则位、不污染冲突分析；
    /// - 容量上限、嵌套深度超限与受限能力错误仍以 `Err` 向上传播。
    ///
    /// # Errors
    ///
    /// 达到容量/深度上限、能力矩阵拒绝或声明驻留失败时返回 [`SheetParseError`]。
    pub fn push_lowered_rule(
        &mut self,
        rule_order: u32,
        selector: &str,
        at_rules: &[(String, String)],
        decls: &[(String, String, bool)],
        label: Option<&str>,
    ) -> Result<Vec<usize>, SheetParseError> {
        run_lowered_rule(self, rule_order, selector, at_rules, decls, label)
    }

    fn stage_pending_layers(
        &self,
        pending: Vec<LayerOrderDecl>,
    ) -> Result<Vec<LayerOrderDecl>, SheetParseError> {
        let mut staged: Vec<LayerOrderDecl> = Vec::new();
        let mut staged_seen: HashMap<String, BuilderLayerSeen> = HashMap::new();
        for decl in pending {
            let existing = self.layer_order_seen.get(&decl.name);
            let local = staged_seen.entry(decl.name.clone()).or_default();
            if existing.is_some_and(|e| e.unconditional) || local.unconditional {
                continue;
            }
            if decl.conditions.is_empty() {
                local.unconditional = true;
            } else {
                let ptr = Arc::as_ptr(&decl.conditions) as *const () as usize;
                if existing.is_some_and(|e| e.cond_slice_ptrs.contains(&ptr))
                    || !local.cond_slice_ptrs.insert(ptr)
                {
                    continue;
                }
            }
            if self.layer_order.len().saturating_add(staged.len()) >= MAX_PARSED_RULES_PER_SHEET {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@layer` declaration count ({MAX_PARSED_RULES_PER_SHEET})"
                )));
            }
            staged.push(decl);
        }
        Ok(staged)
    }

    fn apply_staged_layers(&mut self, staged: Vec<LayerOrderDecl>) {
        let mut committed_anon = false;
        for decl in staged {
            committed_anon |= decl.name.contains("(anonymous#");
            let seen = self.layer_order_seen.entry(decl.name.clone()).or_default();
            if decl.conditions.is_empty() {
                seen.unconditional = true;
            } else {
                let ptr = Arc::as_ptr(&decl.conditions) as *const () as usize;
                seen.cond_slice_ptrs.insert(ptr);
            }
            self.layer_order.push(decl);
        }
        if committed_anon {
            self.anon_batch_seq = self.anon_batch_seq.saturating_add(1);
        }
    }

    fn record_pending_layers(
        &mut self,
        pending: Vec<LayerOrderDecl>,
    ) -> Result<(), SheetParseError> {
        let staged = self.stage_pending_layers(pending)?;
        self.apply_staged_layers(staged);
        Ok(())
    }

    /// 结构化追加一条由前端提升的 `@property` 自定义属性注册，隔离描述符边界防止块逃逸。
    ///
    /// # Errors
    ///
    /// 达到容量/深度上限、能力矩阵拒绝或属性驻留失败时返回 [`SheetParseError`]。
    pub fn push_lowered_property(
        &mut self,
        name: &str,
        descriptors: &[(String, String)],
    ) -> Result<&mut Self, SheetParseError> {
        run_lowered_property(self, name, descriptors)?;
        Ok(self)
    }
}

fn prepare_decl_parts_checked_into(
    ignore_unknown_standard_props: bool,
    check_global_capacity: bool,
    property: &str,
    value: &CssValue,
    raw_value: &str,
    important: bool,
    out: &mut Vec<PreparedDecl>,
) -> Result<bool, SheetParseError> {
    if ignore_unknown_standard_props {
        if PropertyId::is_valid_custom_name(property) {
            if zenui_css::value::validate_declaration_value_str(raw_value, false, true).is_err() {
                return Ok(false);
            }
        } else {
            let lower = property.to_ascii_lowercase();
            if let Some(std_prop) = StandardProperty::from_css_name(&lower)
                && !is_valid_full_cascade_decl(std_prop, value, Some(raw_value))
            {
                // FullCascade 模式下按 CSS Cascade 5 级联前过滤非法静态字面量声明，
                // 避免其遮蔽低优先级合法声明或误走 IACVT。
                return Ok(false);
            }
        }
    }
    match Decl::prepare_from_parts_checked(
        property,
        value,
        raw_value,
        important,
        check_global_capacity,
    ) {
        Ok(p) => {
            out.push(p);
            Ok(true)
        }
        Err(DeclInternError::UnknownProperty(_)) if ignore_unknown_standard_props => {
            // FullCascade 模式下按 CSS Syntax 3 丢弃未收录的供应商前缀属性（如 `-webkit-tap-highlight-color`）。
            Ok(false)
        }
        Err(e) => Err(SheetParseError::Intern(e)),
    }
}

#[derive(Clone, Copy, Debug)]
struct LoweredConfig {
    matrix: CapabilityMatrix,
    selector_profile: SelectorProfile,
    allow_lowered_selectors: bool,
    ignore_unknown_standard_props: bool,
    check_global_capacity: bool,
}

impl LoweredConfig {
    fn for_lowered(matrix: CapabilityMatrix, check_global_capacity: bool) -> Self {
        let is_full = matrix.profile() == CapabilityProfile::FullCascade;
        Self {
            matrix,
            selector_profile: if is_full {
                SelectorProfile::FullCascade
            } else {
                SelectorProfile::Restricted
            },
            allow_lowered_selectors: true,
            ignore_unknown_standard_props: is_full,
            check_global_capacity,
        }
    }
}

struct PreparedLoweredRule<'a> {
    rule_order: u32,
    selector: SelectorList,
    all_conds: Vec<Arc<RuleCondition>>,
    layer_path: Option<String>,
    pending_layer_decls: Vec<LayerOrderDecl>,
    prepared_decls: Vec<PreparedDecl>,
    surviving_indices: Vec<usize>,
    label: Option<&'a str>,
}

trait LoweredSinkState {
    fn config(&self) -> LoweredConfig;
    fn anon_batch_seq(&self) -> u32;
    fn record_pending_layers(
        &mut self,
        pending: Vec<LayerOrderDecl>,
    ) -> Result<(), SheetParseError>;
    fn commit_lowered_rule(
        &mut self,
        prepared: PreparedLoweredRule<'_>,
    ) -> Result<Vec<usize>, SheetParseError>;
    fn commit_lowered_property(
        &mut self,
        prep: PreparedPropertyRule,
    ) -> Result<(), SheetParseError>;
}

fn run_lowered_rule(
    state: &mut impl LoweredSinkState,
    rule_order: u32,
    selector: &str,
    at_rules: &[(String, String)],
    decls: &[(String, String, bool)],
    label: Option<&str>,
) -> Result<Vec<usize>, SheetParseError> {
    let cfg = state.config();
    let is_current = cfg.matrix.profile() == CapabilityProfile::Current;
    if at_rules.len() > MAX_BLOCK_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
        )));
    }

    let batch_id = state.anon_batch_seq();
    let mut anon_seq = 0usize;
    let mut all_conds: Vec<Arc<RuleCondition>> = Vec::with_capacity(at_rules.len());
    let mut doc_conds: Vec<Arc<RuleCondition>> = Vec::new();
    let mut layer_path: Option<String> = None;
    let mut layer_budget = 0usize;
    let mut pending_layer_decls: Vec<LayerOrderDecl> = Vec::new();

    for (raw_name, raw_params) in at_rules {
        let trimmed_name = raw_name.trim_ascii().to_ascii_lowercase();
        let trimmed_params = zenui_css::lexer::trim_css_ascii_ws(raw_params);
        match trimmed_name.as_str() {
            "@media" => {
                let mq = if is_current {
                    match parse_media_query_list(trimmed_params, cfg.selector_profile) {
                        Ok(mq) => mq,
                        Err(err) => return Err(SheetParseError::Parse(err.to_string())),
                    }
                } else {
                    match parse_media_query_list_full_cascade(trimmed_params) {
                        Ok(Some(mq)) => mq,
                        Ok(None) => {
                            state.record_pending_layers(pending_layer_decls)?;
                            return Ok(Vec::new());
                        }
                        Err(err) if is_hard_resource_limit_error(&err) => {
                            return Err(SheetParseError::Parse(err.to_string()));
                        }
                        Err(_) => {
                            state.record_pending_layers(pending_layer_decls)?;
                            return Ok(Vec::new());
                        }
                    }
                };
                if !mq.queries.is_empty() {
                    let cond = Arc::new(RuleCondition::Media(mq));
                    all_conds.push(Arc::clone(&cond));
                    doc_conds.push(cond);
                }
            }
            "@supports" => {
                if !is_current && trimmed_params.is_empty() {
                    state.record_pending_layers(pending_layer_decls)?;
                    return Ok(Vec::new());
                }
                let sup = match parse_supports_condition(trimmed_params, cfg.selector_profile) {
                    Ok(sup) => sup,
                    Err(err) if is_current || is_hard_resource_limit_error(&err) => {
                        return Err(SheetParseError::Parse(err.to_string()));
                    }
                    Err(_) => {
                        state.record_pending_layers(pending_layer_decls)?;
                        return Ok(Vec::new());
                    }
                };
                let cond = Arc::new(RuleCondition::Supports(sup));
                all_conds.push(Arc::clone(&cond));
                doc_conds.push(cond);
            }
            "@container" => {
                if !is_current && trimmed_params.is_empty() {
                    state.record_pending_layers(pending_layer_decls)?;
                    return Ok(Vec::new());
                }
                let cq = match parse_container_query_list(trimmed_params, cfg.selector_profile) {
                    Ok(cq) => cq,
                    Err(err) if is_current || is_hard_resource_limit_error(&err) => {
                        return Err(SheetParseError::Parse(err.to_string()));
                    }
                    Err(_) => {
                        state.record_pending_layers(pending_layer_decls)?;
                        return Ok(Vec::new());
                    }
                };
                all_conds.push(Arc::new(RuleCondition::Container(cq)));
            }
            "@starting-style" => {
                if !trimmed_params.is_empty() {
                    if is_current {
                        return Err(SheetParseError::Parse(
                            "`@starting-style` does not take a prelude".to_owned(),
                        ));
                    }
                    state.record_pending_layers(pending_layer_decls)?;
                    return Ok(Vec::new());
                }
                all_conds.push(Arc::new(RuleCondition::StartingStyle));
            }
            "@layer" => {
                if is_current {
                    return Err(SheetParseError::Capability(CapabilityError::new(
                        "@layer",
                        CapabilityStatus::Unsupported {
                            reason: "`@layer` cascade layers require the full cascade profile",
                            suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
                        },
                    )));
                }
                let (seg, seg_budget) = match parse_single_layer_name(trimmed_params) {
                    Ok(Some(name)) => {
                        let len = name.len();
                        (name, len)
                    }
                    Ok(None) => {
                        anon_seq += 1;
                        (
                            format!("(anonymous#b{batch_id}_{anon_seq})"),
                            ANON_LAYER_BUDGET_BYTES,
                        )
                    }
                    Err(err) if is_hard_resource_limit_error(&err) => {
                        return Err(SheetParseError::Parse(err.to_string()));
                    }
                    Err(_) => {
                        state.record_pending_layers(pending_layer_decls)?;
                        return Ok(Vec::new());
                    }
                };
                let next_budget = if layer_path.is_some() {
                    layer_budget.saturating_add(1).saturating_add(seg_budget)
                } else {
                    seg_budget
                };
                if next_budget > MAX_LAYER_NAME_BYTES {
                    return Err(SheetParseError::Parse(format!(
                        "`@layer` qualified name exceeds maximum byte length ({MAX_LAYER_NAME_BYTES})"
                    )));
                }
                let qualified = match &layer_path {
                    Some(parent) => format!("{parent}.{seg}"),
                    None => seg,
                };
                pending_layer_decls.push(LayerOrderDecl {
                    name: qualified.clone(),
                    conditions: Arc::from(doc_conds.as_slice()),
                });
                layer_path = Some(qualified);
                layer_budget = next_budget;
            }
            _ => {
                if is_current {
                    return Err(SheetParseError::Capability(CapabilityError::new(
                        trimmed_name,
                        CapabilityStatus::Unsupported {
                            reason: "at-rule is not supported under `CapabilityMatrix::CURRENT`",
                            suggestion: "use `@media`, `@container`, `@supports`, or `@starting-style` under `CapabilityMatrix::CURRENT`",
                        },
                    )));
                }
                state.record_pending_layers(pending_layer_decls)?;
                return Ok(Vec::new());
            }
        }
    }

    let raw_sel = if is_current && cfg.allow_lowered_selectors {
        parse_selector_list_unforgiving(selector, SelectorProfile::FullCascade)
    } else {
        parse_selector_list(selector, cfg.selector_profile)
    };
    let raw_sel = match raw_sel {
        Ok(sel) => sel,
        Err(err) if is_current || is_hard_resource_limit_error(&err) => {
            return Err(SheetParseError::Parse(err.to_string()));
        }
        Err(_) => {
            state.record_pending_layers(pending_layer_decls)?;
            return Ok(Vec::new());
        }
    };
    let parsed_sel = if cfg.selector_profile == SelectorProfile::FullCascade {
        match desugar_top_level_selector(raw_sel) {
            Ok(Some(live)) => live,
            Ok(None) => {
                state.record_pending_layers(pending_layer_decls)?;
                return Ok(Vec::new());
            }
            Err(err) => return Err(SheetParseError::Parse(err.to_string())),
        }
    } else {
        if raw_sel.selectors.is_empty() {
            return Ok(Vec::new());
        }
        raw_sel
    };

    let mut parsed_decls = Vec::with_capacity(decls.len());
    let mut parsed_indices = Vec::with_capacity(decls.len());
    for (idx, (prop, val, important)) in decls.iter().enumerate() {
        if is_current {
            let decl = parse_single_lowered_declaration_strict(prop, val, *important)
                .map_err(|e| SheetParseError::Parse(e.to_string()))?;
            parsed_decls.push(decl);
            parsed_indices.push(idx);
        } else {
            let parsed = parse_single_lowered_declaration(prop, val, *important)
                .map_err(|e| SheetParseError::Parse(e.to_string()))?;
            if let Some(decl) = parsed {
                parsed_decls.push(decl);
                parsed_indices.push(idx);
            }
        }
    }

    if is_current {
        let mut probe = ParsedSheet {
            rules: vec![ParsedRule::Style {
                selector: parsed_sel.clone(),
                declarations: parsed_decls.clone(),
                conditions: Arc::from(all_conds.as_slice()),
                layer: layer_path.as_deref().map(Arc::from),
            }],
            hooks: Vec::new(),
            layer_order: Vec::new(),
            layer_decls: pending_layer_decls.clone(),
        };
        let sel_mode = if cfg.allow_lowered_selectors {
            SelectorCheckMode::Lowered
        } else {
            SelectorCheckMode::Strict
        };
        cfg.matrix
            .check_and_prune_sheet_with_selector_mode(&mut probe, sel_mode)?;
        if probe.rules.is_empty() {
            return Ok(Vec::new());
        }
    }

    let mut prepared_decls = Vec::with_capacity(parsed_decls.len());
    let mut surviving_indices = Vec::with_capacity(parsed_decls.len());
    for (decl, orig_idx) in parsed_decls.into_iter().zip(parsed_indices) {
        if prepare_decl_parts_checked_into(
            cfg.ignore_unknown_standard_props,
            cfg.check_global_capacity,
            &decl.property,
            &decl.value,
            &decl.raw_value,
            decl.important,
            &mut prepared_decls,
        )? {
            surviving_indices.push(orig_idx);
        }
    }

    state.commit_lowered_rule(PreparedLoweredRule {
        rule_order,
        selector: parsed_sel,
        all_conds,
        layer_path,
        pending_layer_decls,
        prepared_decls,
        surviving_indices,
        label,
    })
}

fn run_lowered_property(
    state: &mut impl LoweredSinkState,
    name: &str,
    descriptors: &[(String, String)],
) -> Result<(), SheetParseError> {
    let cfg = state.config();
    let is_current = cfg.matrix.profile() == CapabilityProfile::Current;
    let rule = if is_current {
        parse_property_descriptors_strict(name, descriptors)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?
    } else {
        let Some(rule) = parse_property_descriptors_full_cascade(name, descriptors)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?
        else {
            return Ok(());
        };
        rule
    };
    if is_current {
        let mut probe = ParsedSheet {
            rules: vec![ParsedRule::Property {
                rule: rule.clone(),
                conditions: Arc::from([]),
                layer: None,
            }],
            hooks: Vec::new(),
            layer_order: Vec::new(),
            layer_decls: Vec::new(),
        };
        cfg.matrix.check_and_prune_sheet(&mut probe)?;
        if probe.rules.is_empty() {
            return Ok(());
        }
    }
    if let Some(prep) = prepare_property_rule(
        &rule,
        cfg.ignore_unknown_standard_props,
        cfg.check_global_capacity,
    )? {
        state.commit_lowered_property(prep)?;
    }
    Ok(())
}

impl LoweredSinkState for SheetBuilder {
    fn config(&self) -> LoweredConfig {
        LoweredConfig {
            matrix: self.matrix,
            selector_profile: self.selector_profile,
            allow_lowered_selectors: self.allow_lowered_selectors,
            ignore_unknown_standard_props: self.ignore_unknown_standard_props,
            check_global_capacity: true,
        }
    }

    fn anon_batch_seq(&self) -> u32 {
        self.anon_batch_seq
    }

    fn record_pending_layers(
        &mut self,
        pending: Vec<LayerOrderDecl>,
    ) -> Result<(), SheetParseError> {
        SheetBuilder::record_pending_layers(self, pending)
    }

    fn commit_lowered_rule(
        &mut self,
        prepared: PreparedLoweredRule<'_>,
    ) -> Result<Vec<usize>, SheetParseError> {
        let staged_layers = self.stage_pending_layers(prepared.pending_layer_decls)?;
        if !prepared.prepared_decls.is_empty()
            && self.pending_rules.len() >= MAX_PARSED_RULES_PER_SHEET
        {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum rule count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }

        let saved_relations = self.staged_relations.checkpoint();
        let prepared_plan = if prepared.prepared_decls.is_empty() {
            PreparedRuleRelationPlan::default()
        } else {
            self.staged_relations
                .stage_rule(&prepared.selector, &prepared.all_conds, false)?
        };
        let new_compounds = &self.staged_relations.as_slice()[saved_relations..];
        let (accepted_decls, _, new_compound_ids) =
            match Decl::commit_prepared_sheet_batch(prepared.prepared_decls, &[], new_compounds) {
                Ok(committed) => committed,
                Err(err) => {
                    self.staged_relations.rollback(saved_relations);
                    return Err(err);
                }
            };
        self.committed_relation_ids.extend(new_compound_ids);
        debug_assert_eq!(
            self.committed_relation_ids.len(),
            self.staged_relations.as_slice().len()
        );
        self.apply_staged_layers(staged_layers);

        if accepted_decls.is_empty() {
            return Ok(Vec::new());
        }

        let plan = prepared_plan.commit(
            &self.committed_relation_ids,
            self.staged_relations.as_slice(),
        );
        prepared
            .selector
            .collect_class_hooks_into(&mut self.hooks, &mut self.hooks_seen);
        self.next_auto_order = self
            .next_auto_order
            .max(prepared.rule_order.saturating_add(1));
        let seq = self.next_insertion_seq;
        self.next_insertion_seq = self.next_insertion_seq.saturating_add(1);
        self.pending_rules.push((
            prepared.rule_order,
            seq,
            CompiledRule {
                selector: prepared.selector,
                conditions: Arc::from(prepared.all_conds),
                decls: Arc::from(accepted_decls),
                rule_order: prepared.rule_order,
                layer: prepared.layer_path.map(Arc::from),
                label: prepared.label.map(str::to_owned),
                match_subject_directly: false,
                targets_descendants: false,
                descendant_filter: None,
                plan,
            },
        ));
        Ok(prepared.surviving_indices)
    }

    fn commit_lowered_property(
        &mut self,
        prep: PreparedPropertyRule,
    ) -> Result<(), SheetParseError> {
        let existing_slot = CustomPropId::lookup_existing(&prep.name)
            .and_then(|id| self.latest_unlayered_prop_slot.get(&id).copied());
        if existing_slot.is_none() && self.properties.len() >= MAX_PARSED_RULES_PER_SHEET {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum `@property` count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }
        let (_, prop_ids) = Decl::commit_prepared_batch(Vec::new(), &[prep.name.as_str()])?;
        let prop_name = prop_ids[0];
        let prop = RegisteredProperty {
            name: prop_name,
            syntax: prep.syntax,
            inherits: prep.inherits,
            initial_value: prep.initial_value,
        };
        // 仅在语义、初始值与容量校验全部通过后再按属性名就地更新无层槽位：
        // 后续无效重复 `@property` 绝不覆盖先前有效注册，而合法重复注册保持 O(1) 槽位复用。
        if let Some(slot) = existing_slot {
            self.properties[slot].prop = prop;
        } else {
            let slot = self.properties.len();
            self.properties.push(CompiledPropertyRule {
                prop,
                conditions: Arc::from([]),
                layer: None,
            });
            self.latest_unlayered_prop_slot.insert(prop_name, slot);
        }
        Ok(())
    }
}

/// 面向前端下沉批处理与干跑校验共享的无 ABA 风险 `@layer` 声明追踪器。
///
/// 前端每条下沉规则的条件切片均独立分配且不跨规则共享指针，因此条件 `@layer` 仅在同名
/// 无条件命名 `@layer` 已提交时去重；含匿名段的层名因单调递增的 `anon_batch_seq` 永不复现，
/// 不必驻留去重表且无释放后指针地址复用（ABA）问题。
#[derive(Debug, Default)]
struct LoweredLayerTracker {
    layer_order: Vec<LayerOrderDecl>,
    layer_count: usize,
    unconditional_layers: HashSet<String>,
    anon_batch_seq: u32,
}

impl LoweredLayerTracker {
    fn stage(&self, pending: Vec<LayerOrderDecl>) -> Result<Vec<LayerOrderDecl>, SheetParseError> {
        let mut staged: Vec<LayerOrderDecl> = Vec::new();
        let mut local_uncond: HashSet<String> = HashSet::new();
        for decl in pending {
            if self.unconditional_layers.contains(&decl.name) || local_uncond.contains(&decl.name) {
                continue;
            }
            if decl.conditions.is_empty() {
                local_uncond.insert(decl.name.clone());
            }
            if self.layer_count.saturating_add(staged.len()) >= MAX_PARSED_RULES_PER_SHEET {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@layer` declaration count ({MAX_PARSED_RULES_PER_SHEET})"
                )));
            }
            staged.push(decl);
        }
        Ok(staged)
    }

    fn apply(&mut self, staged: Vec<LayerOrderDecl>, retain: bool) {
        let mut committed_anon = false;
        for decl in staged {
            let has_anon = decl.name.contains("(anonymous#");
            committed_anon |= has_anon;
            if decl.conditions.is_empty() && !has_anon {
                self.unconditional_layers.insert(decl.name.clone());
            }
            self.layer_count = self.layer_count.saturating_add(1);
            if retain {
                self.layer_order.push(decl);
            }
        }
        if committed_anon {
            self.anon_batch_seq = self.anon_batch_seq.saturating_add(1);
        }
    }

    fn record_pending(
        &mut self,
        pending: Vec<LayerOrderDecl>,
        retain: bool,
    ) -> Result<(), SheetParseError> {
        let staged = self.stage(pending)?;
        self.apply(staged, retain);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct LoweredStaged {
    config: LoweredConfig,
    layers: LoweredLayerTracker,
    all_prepared_decls: Vec<PreparedDecl>,
    staged_relations: StagedRelationCompounds,
    staged_rules: Vec<StagedStyleRule>,
    staged_props: Vec<PreparedPropertyRule>,
    staged_keyframes: Vec<StagedKeyframesRule>,
    unlayered_prop_slot: HashMap<String, usize>,
    hooks: Vec<String>,
    hooks_seen: HashSet<String>,
    next_insertion_seq: u32,
}

impl LoweredStaged {
    pub(super) fn new(matrix: CapabilityMatrix) -> Self {
        Self {
            config: LoweredConfig::for_lowered(matrix, false),
            layers: LoweredLayerTracker::default(),
            all_prepared_decls: Vec::new(),
            staged_relations: StagedRelationCompounds::default(),
            staged_rules: Vec::new(),
            staged_props: Vec::new(),
            staged_keyframes: Vec::new(),
            unlayered_prop_slot: HashMap::new(),
            hooks: Vec::new(),
            hooks_seen: HashSet::new(),
            next_insertion_seq: 0,
        }
    }

    pub(super) fn push_lowered_rule(
        &mut self,
        rule_order: u32,
        selector: &str,
        at_rules: &[(String, String)],
        decls: &[(String, String, bool)],
        label: Option<&str>,
    ) -> Result<Vec<usize>, SheetParseError> {
        run_lowered_rule(self, rule_order, selector, at_rules, decls, label)
    }

    pub(super) fn push_lowered_property(
        &mut self,
        name: &str,
        descriptors: &[(String, String)],
    ) -> Result<(), SheetParseError> {
        run_lowered_property(self, name, descriptors)
    }

    pub(super) fn push_lowered_keyframes(
        &mut self,
        name: &str,
        stops: &[super::LoweredKeyframeStop<'_>],
    ) -> Result<(), SheetParseError> {
        if self.staged_keyframes.len() >= MAX_PARSED_RULES_PER_SHEET {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum `@keyframes` count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }
        let saved_decls = self.all_prepared_decls.len();
        let mut staged_stops = Vec::with_capacity(stops.len());
        let mut total_decls = 0usize;
        let is_full = self.config.matrix.profile() == CapabilityProfile::FullCascade;
        let prep_res: Result<(), SheetParseError> = (|| {
            for stop in stops {
                let offsets_bp = stop.offsets_bp;
                let decls = stop.decls;
                let decl_start = self.all_prepared_decls.len();
                for (prop, val) in decls {
                    let parsed = if is_full {
                        match zenui_css::parser::parse_single_lowered_declaration(prop, val, false)
                            .map_err(|e| SheetParseError::Parse(e.to_string()))?
                        {
                            Some(d) => d,
                            None => continue,
                        }
                    } else {
                        zenui_css::parser::parse_single_lowered_declaration_strict(prop, val, false)
                            .map_err(|e| SheetParseError::Parse(e.to_string()))?
                    };
                    let _ = prepare_decl_parts_checked_into(
                        self.config.ignore_unknown_standard_props,
                        self.config.check_global_capacity,
                        &parsed.property,
                        &parsed.value,
                        &parsed.raw_value,
                        false,
                        &mut self.all_prepared_decls,
                    )?;
                }
                let decl_len = self.all_prepared_decls.len() - decl_start;
                total_decls = total_decls.saturating_add(decl_len);
                if total_decls > MAX_KEYFRAME_DECLS_PER_RULE {
                    return Err(SheetParseError::Parse(format!(
                        "`@keyframes` exceeds maximum total declaration count ({MAX_KEYFRAME_DECLS_PER_RULE})"
                    )));
                }
                staged_stops.push(StagedKeyframeStop {
                    offsets_bp: offsets_bp.to_vec(),
                    decl_start,
                    decl_len,
                });
            }
            Ok(())
        })();
        if let Err(err) = prep_res {
            self.all_prepared_decls.truncate(saved_decls);
            return Err(err);
        }
        self.staged_keyframes.push(StagedKeyframesRule {
            name: name.to_owned(),
            stops: staged_stops,
            conditions: Arc::from([]),
            layer: None,
        });
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<CompiledSheet, SheetParseError> {
        let prop_name_refs: Vec<&str> = self.staged_props.iter().map(|p| p.name.as_str()).collect();
        let (committed_decls, committed_prop_ids, committed_compound_ids) =
            Decl::commit_prepared_sheet_batch(
                self.all_prepared_decls,
                &prop_name_refs,
                self.staged_relations.as_slice(),
            )?;

        self.staged_rules
            .sort_by_key(|rule| (rule.primary_order, rule.seq));
        let mut rules: Vec<CompiledRule> = self
            .staged_rules
            .into_iter()
            .map(|staged| {
                let decls =
                    &committed_decls[staged.decl_start..staged.decl_start + staged.decl_len];
                let plan = staged
                    .prepared_plan
                    .commit(&committed_compound_ids, self.staged_relations.as_slice());
                CompiledRule {
                    selector: staged.selector,
                    conditions: staged.conditions,
                    decls: Arc::from(decls),
                    rule_order: 0,
                    layer: staged.layer,
                    label: staged.label,
                    match_subject_directly: false,
                    targets_descendants: false,
                    descendant_filter: None,
                    plan,
                }
            })
            .collect();
        let meta = super::finalize_compiled_rules(&mut rules);
        let properties: Vec<CompiledPropertyRule> = self
            .staged_props
            .into_iter()
            .zip(committed_prop_ids)
            .map(|(prep, prop_id)| CompiledPropertyRule {
                prop: RegisteredProperty {
                    name: prop_id,
                    syntax: prep.syntax,
                    inherits: prep.inherits,
                    initial_value: prep.initial_value,
                },
                conditions: Arc::from([]),
                layer: None,
            })
            .collect();
        let mut keyframes = Vec::with_capacity(self.staged_keyframes.len());
        let mut keyframe_conditions = Vec::with_capacity(self.staged_keyframes.len());
        let mut keyframe_layers = Vec::with_capacity(self.staged_keyframes.len());
        for staged in self.staged_keyframes {
            let stops = staged
                .stops
                .into_iter()
                .map(|stop| KeyframeStopDef {
                    offsets_bp: stop.offsets_bp,
                    decls: Arc::from(
                        &committed_decls[stop.decl_start..stop.decl_start + stop.decl_len],
                    ),
                })
                .collect();
            keyframes.push(KeyframesDef {
                name: staged.name,
                stops,
            });
            keyframe_conditions.push(staged.conditions);
            keyframe_layers.push(staged.layer);
        }
        Ok(CompiledSheet {
            data: Arc::new(CompiledSheetData {
                rules,
                properties,
                keyframes,
                keyframe_conditions,
                keyframe_layers,
                hooks: self.hooks,
                layer_order: self.layers.layer_order,
                checked_current: self.config.matrix.profile() == CapabilityProfile::Current,
                theme_defaults: Arc::from([]),
                deps: meta.deps,
                targets_descendants: meta.targets_descendants,
                descendant_has_container_queries: meta.descendant_has_container_queries,
                pseudo_element_mask: meta.pseudo_element_mask,
                descendant_pseudo_element_mask: meta.descendant_pseudo_element_mask,
            }),
        })
    }
}

impl LoweredSinkState for LoweredStaged {
    fn config(&self) -> LoweredConfig {
        self.config
    }

    fn anon_batch_seq(&self) -> u32 {
        self.layers.anon_batch_seq
    }

    fn record_pending_layers(
        &mut self,
        pending: Vec<LayerOrderDecl>,
    ) -> Result<(), SheetParseError> {
        self.layers.record_pending(pending, true)
    }

    fn commit_lowered_rule(
        &mut self,
        prepared: PreparedLoweredRule<'_>,
    ) -> Result<Vec<usize>, SheetParseError> {
        let staged_layers = self.layers.stage(prepared.pending_layer_decls)?;
        if !prepared.prepared_decls.is_empty()
            && self.staged_rules.len() >= MAX_PARSED_RULES_PER_SHEET
        {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum rule count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }
        if prepared.prepared_decls.is_empty() {
            self.layers.apply(staged_layers, true);
            return Ok(Vec::new());
        }
        let prepared_plan =
            self.staged_relations
                .stage_rule(&prepared.selector, &prepared.all_conds, false)?;
        self.layers.apply(staged_layers, true);
        let decl_start = self.all_prepared_decls.len();
        let decl_len = prepared.prepared_decls.len();
        self.all_prepared_decls.extend(prepared.prepared_decls);
        prepared
            .selector
            .collect_class_hooks_into(&mut self.hooks, &mut self.hooks_seen);
        let seq = self.next_insertion_seq;
        self.next_insertion_seq = self.next_insertion_seq.saturating_add(1);
        self.staged_rules.push(StagedStyleRule {
            primary_order: prepared.rule_order,
            seq,
            selector: prepared.selector,
            conditions: Arc::from(prepared.all_conds),
            decl_start,
            decl_len,
            layer: prepared.layer_path.map(Arc::from),
            label: prepared.label.map(str::to_owned),
            prepared_plan,
        });
        Ok(prepared.surviving_indices)
    }

    fn commit_lowered_property(
        &mut self,
        prep: PreparedPropertyRule,
    ) -> Result<(), SheetParseError> {
        if let Some(&slot) = self.unlayered_prop_slot.get(&prep.name) {
            self.staged_props[slot] = prep;
            return Ok(());
        }
        if self.staged_props.len() >= MAX_PARSED_RULES_PER_SHEET {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum `@property` count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }
        let slot = self.staged_props.len();
        self.unlayered_prop_slot.insert(prep.name.clone(), slot);
        self.staged_props.push(prep);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct LoweredDryRun {
    config: LoweredConfig,
    layers: LoweredLayerTracker,
    staged_relations: StagedRelationCompounds,
    rule_count: usize,
    unlayered_props: HashSet<String>,
}

impl LoweredDryRun {
    pub(super) fn new(matrix: CapabilityMatrix) -> Self {
        Self {
            config: LoweredConfig::for_lowered(matrix, false),
            layers: LoweredLayerTracker::default(),
            staged_relations: StagedRelationCompounds::default(),
            rule_count: 0,
            unlayered_props: HashSet::new(),
        }
    }

    pub(super) fn check_lowered_rule(
        &mut self,
        selector: &str,
        at_rules: &[(String, String)],
        decls: &[(String, String, bool)],
    ) -> Result<(), SheetParseError> {
        let _ = run_lowered_rule(self, 0, selector, at_rules, decls, None)?;
        Ok(())
    }

    pub(super) fn check_lowered_property(
        &mut self,
        name: &str,
        descriptors: &[(String, String)],
    ) -> Result<(), SheetParseError> {
        run_lowered_property(self, name, descriptors)
    }
}

impl LoweredSinkState for LoweredDryRun {
    fn config(&self) -> LoweredConfig {
        self.config
    }

    fn anon_batch_seq(&self) -> u32 {
        self.layers.anon_batch_seq
    }

    fn record_pending_layers(
        &mut self,
        pending: Vec<LayerOrderDecl>,
    ) -> Result<(), SheetParseError> {
        self.layers.record_pending(pending, false)
    }

    fn commit_lowered_rule(
        &mut self,
        prepared: PreparedLoweredRule<'_>,
    ) -> Result<Vec<usize>, SheetParseError> {
        let staged_layers = self.layers.stage(prepared.pending_layer_decls)?;
        if !prepared.prepared_decls.is_empty() && self.rule_count >= MAX_PARSED_RULES_PER_SHEET {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum rule count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }
        if !prepared.prepared_decls.is_empty() {
            let _ =
                self.staged_relations
                    .stage_rule(&prepared.selector, &prepared.all_conds, false)?;
            self.rule_count = self.rule_count.saturating_add(1);
        }
        self.layers.apply(staged_layers, false);
        Ok(prepared.surviving_indices)
    }

    fn commit_lowered_property(
        &mut self,
        prep: PreparedPropertyRule,
    ) -> Result<(), SheetParseError> {
        if !self.unlayered_props.contains(&prep.name) {
            if self.unlayered_props.len() >= MAX_PARSED_RULES_PER_SHEET {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@property` count ({MAX_PARSED_RULES_PER_SHEET})"
                )));
            }
            self.unlayered_props.insert(prep.name);
        }
        Ok(())
    }
}
