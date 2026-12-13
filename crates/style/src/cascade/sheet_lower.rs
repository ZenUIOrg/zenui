//! 结构化前端下沉规则与 `@property` 注册入口。
//!
//! 隔离选择器、外层 at-rule 列表与单条 `(property, value, important)` 声明的解析边界，
//! 避免字符串拼接重解析导致的注释隐藏花括号注入与整批中止，同时向调用方返回实际存活声明索引。

use std::sync::Arc;

use zenui_css::at_rule::{
    MAX_LAYER_NAME_BYTES, MAX_PARSED_RULES_PER_SHEET, parse_container_query,
    parse_media_query_list, parse_supports_condition,
};
use zenui_css::lexer::ParseError;
use zenui_css::parser::{
    LayerOrderDecl, MAX_BLOCK_DEPTH, ParsedRule, ParsedSheet, RuleCondition,
    parse_property_descriptors_full_cascade, parse_single_layer_name,
    parse_single_lowered_declaration,
};
use zenui_css::selector::parse_selector_list;

use super::{
    CapabilityProfile, CompiledPropertyRule, CompiledRule, SheetBuilder, SheetParseError,
    convert_property_rule,
};

fn is_hard_parse_limit_error(err: &ParseError) -> bool {
    let msg = err.message();
    msg.contains("exceeds maximum")
        || msg.contains("unterminated")
        || msg.contains("nested rules are not allowed")
}

impl SheetBuilder {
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
        let parsed_sel = match parse_selector_list(selector, self.selector_profile) {
            Ok(sel) => sel,
            Err(err) if is_hard_parse_limit_error(&err) => {
                return Err(SheetParseError::Parse(err.to_string()));
            }
            Err(_) => return Ok(Vec::new()),
        };
        if parsed_sel.selectors.is_empty() {
            return Ok(Vec::new());
        }
        if at_rules.len() > MAX_BLOCK_DEPTH {
            return Err(SheetParseError::Parse(format!(
                "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
            )));
        }

        let batch_id = self.anon_batch_seq;
        self.anon_batch_seq = self.anon_batch_seq.saturating_add(1);
        let mut anon_seq = 0usize;
        let mut all_conds: Vec<Arc<RuleCondition>> = Vec::with_capacity(at_rules.len());
        let mut doc_conds: Vec<Arc<RuleCondition>> = Vec::new();
        let mut layer_path: Option<String> = None;
        let mut pending_layer_decls: Vec<LayerOrderDecl> = Vec::new();

        for (raw_name, raw_params) in at_rules {
            let trimmed_name = raw_name.trim().to_ascii_lowercase();
            let trimmed_params = raw_params.trim();
            match trimmed_name.as_str() {
                "@media" => {
                    if trimmed_params.is_empty() {
                        continue;
                    }
                    let mq = match parse_media_query_list(trimmed_params, self.selector_profile) {
                        Ok(mq) => mq,
                        Err(err) if is_hard_parse_limit_error(&err) => {
                            return Err(SheetParseError::Parse(err.to_string()));
                        }
                        Err(_) => return Ok(Vec::new()),
                    };
                    let cond = Arc::new(RuleCondition::Media(mq));
                    all_conds.push(Arc::clone(&cond));
                    doc_conds.push(cond);
                }
                "@supports" => {
                    if trimmed_params.is_empty() {
                        return Ok(Vec::new());
                    }
                    let sup = match parse_supports_condition(trimmed_params, self.selector_profile)
                    {
                        Ok(sup) => sup,
                        Err(err) if is_hard_parse_limit_error(&err) => {
                            return Err(SheetParseError::Parse(err.to_string()));
                        }
                        Err(_) => return Ok(Vec::new()),
                    };
                    let cond = Arc::new(RuleCondition::Supports(sup));
                    all_conds.push(Arc::clone(&cond));
                    doc_conds.push(cond);
                }
                "@container" => {
                    if trimmed_params.is_empty() {
                        return Ok(Vec::new());
                    }
                    let cq = match parse_container_query(trimmed_params, self.selector_profile) {
                        Ok(cq) => cq,
                        Err(err) if is_hard_parse_limit_error(&err) => {
                            return Err(SheetParseError::Parse(err.to_string()));
                        }
                        Err(_) => return Ok(Vec::new()),
                    };
                    all_conds.push(Arc::new(RuleCondition::Container(cq)));
                }
                "@starting-style" => {
                    if !trimmed_params.is_empty() {
                        return Ok(Vec::new());
                    }
                    all_conds.push(Arc::new(RuleCondition::StartingStyle));
                }
                "@layer" => {
                    let seg = match parse_single_layer_name(trimmed_params) {
                        Ok(Some(name)) => name,
                        Ok(None) => {
                            anon_seq += 1;
                            format!("(anonymous#b{batch_id}_{anon_seq})")
                        }
                        Err(err) if is_hard_parse_limit_error(&err) => {
                            return Err(SheetParseError::Parse(err.to_string()));
                        }
                        Err(_) => return Ok(Vec::new()),
                    };
                    let qualified = match &layer_path {
                        Some(parent) => {
                            if parent.len().saturating_add(1).saturating_add(seg.len())
                                > MAX_LAYER_NAME_BYTES
                            {
                                return Err(SheetParseError::Parse(format!(
                                    "`@layer` qualified name exceeds maximum byte length ({MAX_LAYER_NAME_BYTES})"
                                )));
                            }
                            format!("{parent}.{seg}")
                        }
                        None => seg,
                    };
                    pending_layer_decls.push(LayerOrderDecl {
                        name: qualified.clone(),
                        conditions: Arc::from(doc_conds.as_slice()),
                    });
                    layer_path = Some(qualified);
                }
                _ => return Ok(Vec::new()),
            }
        }

        let mut parsed_decls = Vec::with_capacity(decls.len());
        let mut parsed_indices = Vec::with_capacity(decls.len());
        for (idx, (prop, val, important)) in decls.iter().enumerate() {
            let parsed = parse_single_lowered_declaration(prop, val, *important)
                .map_err(|e| SheetParseError::Parse(e.to_string()))?;
            if let Some(decl) = parsed {
                parsed_decls.push(decl);
                parsed_indices.push(idx);
            }
        }

        if self.matrix.profile() == CapabilityProfile::Current {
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
            self.matrix.check_and_prune_sheet(&mut probe)?;
            if probe.rules.is_empty() {
                return Ok(Vec::new());
            }
        }

        let mut accepted_decls = Vec::with_capacity(parsed_decls.len());
        let mut surviving_indices = Vec::with_capacity(parsed_decls.len());
        for (decl, orig_idx) in parsed_decls.into_iter().zip(parsed_indices) {
            let converted = self.convert_declarations(std::slice::from_ref(&decl))?;
            if let Some(d) = converted.into_iter().next() {
                accepted_decls.push(d);
                surviving_indices.push(orig_idx);
            }
        }

        for decl in pending_layer_decls {
            let seen = self.layer_order_seen.entry(decl.name.clone()).or_default();
            if seen.unconditional {
                continue;
            }
            if decl.conditions.is_empty() {
                seen.unconditional = true;
            } else {
                let ptr = Arc::as_ptr(&decl.conditions) as *const () as usize;
                if !seen.cond_slice_ptrs.insert(ptr) {
                    continue;
                }
            }
            if self.layer_order.len() >= MAX_PARSED_RULES_PER_SHEET {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@layer` declaration count ({MAX_PARSED_RULES_PER_SHEET})"
                )));
            }
            self.layer_order.push(decl);
        }

        if accepted_decls.is_empty() {
            return Ok(Vec::new());
        }

        parsed_sel.collect_class_hooks_into(&mut self.hooks, &mut self.hooks_seen);
        self.next_auto_order = self.next_auto_order.max(rule_order.saturating_add(1));
        let seq = self.next_insertion_seq;
        self.next_insertion_seq = self.next_insertion_seq.saturating_add(1);
        if self.pending_rules.len() >= MAX_PARSED_RULES_PER_SHEET {
            return Err(SheetParseError::Parse(format!(
                "stylesheet exceeds maximum rule count ({MAX_PARSED_RULES_PER_SHEET})"
            )));
        }
        self.pending_rules.push((
            rule_order,
            seq,
            CompiledRule {
                selector: parsed_sel,
                conditions: Arc::from(all_conds),
                decls: Arc::from(accepted_decls),
                rule_order,
                layer: layer_path.map(Arc::from),
                label: label.map(str::to_owned),
                match_subject_directly: false,
            },
        ));
        Ok(surviving_indices)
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
        let Some(rule) = parse_property_descriptors_full_cascade(name, descriptors)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?
        else {
            return Ok(self);
        };
        if self.matrix.profile() == CapabilityProfile::Current {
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
            self.matrix.check_and_prune_sheet(&mut probe)?;
            if probe.rules.is_empty() {
                return Ok(self);
            }
        }
        if let Some(prop) = convert_property_rule(&rule, self.ignore_unknown_standard_props)? {
            if self.properties.len() >= MAX_PARSED_RULES_PER_SHEET {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@property` count ({MAX_PARSED_RULES_PER_SHEET})"
                )));
            }
            self.properties.push(CompiledPropertyRule {
                prop,
                conditions: Arc::from([]),
                layer: None,
            });
        }
        Ok(self)
    }
}
