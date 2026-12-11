//! 自定义属性（`--*`）求值、确定性活跃依赖图 + Tarjan SCC 循环检测、`var()`/`attr()` 代换与 `direction` 优先求值。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css::parser::parse_inline_style;
use zenui_css::value::{CssValue, CssWideKeyword};

use super::calc_eval::{
    CalcContext, EvalQty, css_round_to_i32, eval_css_qty, format_css_number, format_css_px,
};
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited, RegisteredProps};
use super::facts::{Environment, Facts, ResolveError};
use super::property::{CustomPropId, PropertyId};
use super::property_syntax::matches_public_syntax_runtime;
use super::resolve::{
    MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PropertyTrace, RawCandidate, select_winner_index,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::shorthand::serialize_css_value_raw;
use super::types::CascadeDirection;
use super::value::{Value, css_value_contains_var};

#[derive(Clone, Debug)]
enum SlotState {
    Pending {
        raw: String,
        def: Option<RegisteredProperty>,
        steps: usize,
    },
    Done(CustomPropValue),
}

pub(crate) struct CustomResolver<'a> {
    prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
    raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
    facts: &'a Facts,
    inherited: &'a Inherited,
    parent_style: Option<&'a ComputedStyle>,
    env: &'a Environment,
    states: BTreeMap<CustomPropId, SlotState>,
    winners: BTreeMap<CustomPropId, (Option<String>, Vec<String>, bool)>,
    pending_em: Vec<(CustomPropId, String)>,
}

impl<'a> CustomResolver<'a> {
    pub(crate) fn new(
        prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
        raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
        facts: &'a Facts,
        inherited: &'a Inherited,
        parent_style: Option<&'a ComputedStyle>,
        env: &'a Environment,
    ) -> Self {
        Self {
            prop_defs,
            raw_custom,
            facts,
            inherited,
            parent_style,
            env,
            states: BTreeMap::new(),
            winners: BTreeMap::new(),
            pending_em: Vec::new(),
        }
    }

    /// 以迭代活跃依赖图归约 + Tarjan 强连通分量检测解析全部自定义属性，
    /// 保证循环失效结果完全不依赖全局 `CustomPropId` 驻留次序且回退不会破坏循环判定。
    pub(crate) fn resolve_all(&mut self) -> Result<(), ResolveError> {
        let mut all_ids: BTreeSet<CustomPropId> = BTreeSet::new();
        all_ids.extend(self.raw_custom.keys().copied());
        all_ids.extend(self.prop_defs.keys().copied());
        if let Some(ref inherited_props) = self.inherited.custom_props {
            all_ids.extend(inherited_props.values.keys().copied());
        }
        for (id, _) in self.env.theme_vars.iter() {
            all_ids.insert(id);
        }

        // 1. 种子初始化：完成各自定义属性级联胜出选择、CSS-wide 关键字及不含 `var()` 的直接值。
        for id in all_ids {
            self.seed_one(id)?;
        }

        // 2. 固定点迭代：DAG 归约 + Tarjan SCC 循环消除。
        let max_rounds = self.states.len().saturating_add(2);
        for _ in 0..max_rounds {
            self.reduce_pending_dag()?;

            let pending_ids: Vec<CustomPropId> = self
                .states
                .iter()
                .filter_map(|(&id, st)| matches!(st, SlotState::Pending { .. }).then_some(id))
                .collect();
            if pending_ids.is_empty() {
                break;
            }

            let cyclic = self.find_cyclic_pending(&pending_ids);
            if cyclic.is_empty() {
                // 理论不可达（所有剩余 Pending 节点都有有效出边），保守全部标记为 IACVT 防止死循环。
                for id in pending_ids {
                    self.mark_pending_iacvt(id);
                }
                break;
            }
            for id in cyclic {
                self.mark_pending_iacvt(id);
            }
        }
        Ok(())
    }

    fn seed_one(&mut self, id: CustomPropId) -> Result<(), ResolveError> {
        let def = self.prop_defs.get(&id).cloned();
        let cands = self.raw_custom.get(&id);
        let win_idx = cands.and_then(|list| {
            select_winner_index(
                list,
                |c| c.key,
                |c| c.origin,
                |c| c.logical_layer,
                |c| match c.decl.value {
                    Value::Wide(kw) => Some(kw.to_css()),
                    _ => None,
                },
            )
        });

        let mut iacvt = false;
        let state = if let (Some(list), Some(idx)) = (cands, win_idx) {
            let winner = &list[idx];
            match winner.decl.value {
                Value::Wide(kw) => {
                    let val = match kw.to_css() {
                        CssWideKeyword::Initial => self.initial_for(def.as_ref()),
                        CssWideKeyword::Inherit => self.inherit_for(id, def.as_ref(), true),
                        CssWideKeyword::Unset
                        | CssWideKeyword::Revert
                        | CssWideKeyword::RevertLayer => self.unset_for(id, def.as_ref()),
                    };
                    SlotState::Done(val)
                }
                Value::Empty => {
                    if let Some(ref d) = def
                        && d.syntax != PropertySyntax::Universal
                    {
                        iacvt = true;
                        SlotState::Done(self.unset_for(id, Some(d)))
                    } else {
                        SlotState::Done(CustomPropValue::Valid(String::new()))
                    }
                }
                _ => {
                    let raw = winner
                        .decl
                        .value
                        .author_custom_text()
                        .or_else(|| winner.decl.value.raw_var_text())
                        .unwrap_or_else(|| {
                            serialize_css_value_raw(&winner.decl.value.to_css_value())
                        });
                    if contains_var_call_ascii(&raw) {
                        SlotState::Pending {
                            raw,
                            def: def.clone(),
                            steps: 0,
                        }
                    } else {
                        let (val, failed) = self.finalize_raw_value(id, &raw, def.as_ref());
                        iacvt = failed;
                        SlotState::Done(val)
                    }
                }
            }
        } else {
            SlotState::Done(self.unset_for(id, def.as_ref()))
        };

        if let Some(list) = cands {
            let winner_lbl = win_idx.and_then(|i| list[i].label.clone());
            let mut matched: Vec<String> = list.iter().filter_map(|c| c.label.clone()).collect();
            matched.sort();
            matched.dedup();
            self.winners.insert(id, (winner_lbl, matched, iacvt));
        }
        self.states.insert(id, state);
        Ok(())
    }

    fn reduce_pending_dag(&mut self) -> Result<(), ResolveError> {
        loop {
            let mut progress = false;
            let pending_ids: Vec<CustomPropId> = self
                .states
                .iter()
                .filter_map(|(&id, st)| matches!(st, SlotState::Pending { .. }).then_some(id))
                .collect();

            for id in pending_ids {
                let Some(SlotState::Pending { raw, def, steps }) = self.states.get(&id).cloned()
                else {
                    continue;
                };
                match self.reduce_one_step(id, &raw, steps)? {
                    StepOutcome::StillWaiting => {}
                    StepOutcome::Reduced {
                        next_raw,
                        next_steps,
                    } => {
                        if contains_var_call_ascii(&next_raw) {
                            self.states.insert(
                                id,
                                SlotState::Pending {
                                    raw: next_raw,
                                    def,
                                    steps: next_steps,
                                },
                            );
                        } else {
                            let (val, failed) =
                                self.finalize_raw_value(id, &next_raw, def.as_ref());
                            if failed && let Some(entry) = self.winners.get_mut(&id) {
                                entry.2 = true;
                            }
                            self.states.insert(id, SlotState::Done(val));
                        }
                        progress = true;
                    }
                    StepOutcome::Invalid => {
                        self.mark_pending_iacvt(id);
                        progress = true;
                    }
                }
            }

            if !progress {
                break;
            }
        }
        Ok(())
    }

    fn reduce_one_step(
        &self,
        owner: CustomPropId,
        raw: &str,
        steps: usize,
    ) -> Result<StepOutcome, ResolveError> {
        let Ok(tokens) = tokenize(raw) else {
            return Ok(StepOutcome::Invalid);
        };
        let mut out = String::with_capacity(raw.len());
        let mut changed = false;
        let mut max_steps = steps;
        let mut i = 0;

        while i < tokens.len() {
            let tok = &tokens[i];
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("var")
            {
                let Some(close_idx) = find_matching_paren(&tokens, i) else {
                    return Ok(StepOutcome::Invalid);
                };
                let inner = &tokens[i + 1..close_idx];
                let Some((var_name, fallback_slice)) = split_var_args(raw, inner) else {
                    return Ok(StepOutcome::Invalid);
                };
                let target_lookup = self.lookup_custom_state(&var_name);
                match target_lookup {
                    CustomLookup::Pending => {
                        // 目标仍在待定集合中，保留当前 `var(...)` 不展开，等待后续归约或 SCC 判环。
                        let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        out.push_str(&raw[tok.span.offset..end_off]);
                        i = close_idx + 1;
                        continue;
                    }
                    CustomLookup::Valid(rep) => {
                        let next_step = steps.saturating_add(1);
                        if next_step > MAX_VAR_DEPTH {
                            return Err(ResolveError::EvalDepthExceeded {
                                property: owner.as_str().to_owned(),
                            });
                        }
                        max_steps = max_steps.max(next_step);
                        let prev_tok = i
                            .checked_sub(1)
                            .and_then(|p| tokens.get(p))
                            .map(|t| &t.token);
                        let next_tok = tokens.get(close_idx + 1).map(|t| &t.token);
                        push_token_safe(&mut out, prev_tok, &rep, next_tok);
                        if out.len() > MAX_VAR_EXPANDED_BYTES {
                            return Err(ResolveError::EvalDepthExceeded {
                                property: owner.as_str().to_owned(),
                            });
                        }
                        changed = true;
                        i = close_idx + 1;
                        continue;
                    }
                    CustomLookup::GuaranteedInvalid | CustomLookup::Missing => {
                        if let Some(fb_raw) = fallback_slice {
                            let next_step = steps.saturating_add(1);
                            if next_step > MAX_VAR_DEPTH {
                                return Err(ResolveError::EvalDepthExceeded {
                                    property: owner.as_str().to_owned(),
                                });
                            }
                            max_steps = max_steps.max(next_step);
                            let prev_tok = i
                                .checked_sub(1)
                                .and_then(|p| tokens.get(p))
                                .map(|t| &t.token);
                            let next_tok = tokens.get(close_idx + 1).map(|t| &t.token);
                            push_token_safe(&mut out, prev_tok, fb_raw, next_tok);
                            if out.len() > MAX_VAR_EXPANDED_BYTES {
                                return Err(ResolveError::EvalDepthExceeded {
                                    property: owner.as_str().to_owned(),
                                });
                            }
                            changed = true;
                            i = close_idx + 1;
                            continue;
                        }
                        if self.env.strict_theme_tokens
                            && matches!(target_lookup, CustomLookup::Missing)
                        {
                            return Err(ResolveError::MissingThemeToken { name: var_name });
                        }
                        return Ok(StepOutcome::Invalid);
                    }
                }
            }
            let slice = &raw[tok.span.offset..tok.span.offset + tok.span.len];
            out.push_str(slice);
            i += 1;
        }

        if changed {
            Ok(StepOutcome::Reduced {
                next_raw: out,
                next_steps: max_steps,
            })
        } else if !contains_var_call_ascii(&out) {
            // 源码文本偶然包含 `var(`（例如在字符串字面量内部），但词法流中并无真正的 `var()` 调用。
            Ok(StepOutcome::Reduced {
                next_raw: out,
                next_steps: steps,
            })
        } else {
            // 若词法层检查未发现任何真正顶层 `var()`，也直接结束。
            let has_real_var = tokens.iter().any(
                |t| matches!(&t.token, CssToken::Function(n) if n.eq_ignore_ascii_case("var")),
            );
            if !has_real_var {
                Ok(StepOutcome::Reduced {
                    next_raw: out,
                    next_steps: steps,
                })
            } else {
                Ok(StepOutcome::StillWaiting)
            }
        }
    }

    /// 收集当前所有 `Pending` 节点构成的活跃依赖图，并用 Tarjan SCC 找出全部处于环中的节点。
    fn find_cyclic_pending(&self, pending_ids: &[CustomPropId]) -> Vec<CustomPropId> {
        let index_of: BTreeMap<CustomPropId, usize> = pending_ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        let n = pending_ids.len();
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];

        for (u, &id) in pending_ids.iter().enumerate() {
            let Some(SlotState::Pending { raw, .. }) = self.states.get(&id) else {
                continue;
            };
            let Ok(tokens) = tokenize(raw) else {
                continue;
            };
            let mut i = 0;
            while i < tokens.len() {
                if let CssToken::Function(name) = &tokens[i].token
                    && name.eq_ignore_ascii_case("var")
                    && let Some(close_idx) = find_matching_paren(&tokens, i)
                {
                    let inner = &tokens[i + 1..close_idx];
                    if let Some((var_name, _)) = split_var_args(raw, inner)
                        && let Ok(PropertyId::Custom(target_id)) =
                            PropertyId::try_from_css_name(&var_name)
                        && let Some(&v) = index_of.get(&target_id)
                        && !adj[u].contains(&v)
                    {
                        adj[u].push(v);
                    }
                    // 仅追踪顶层活跃依赖；未激活的 fallback 内部不构成当前依赖边。
                    i = close_idx + 1;
                    continue;
                }
                i += 1;
            }
        }

        // Tarjan SCC（无界递归改为迭代式栈，确保深依赖链也不发生栈溢出）。
        let mut disc = vec![usize::MAX; n];
        let mut low = vec![0usize; n];
        let mut on_stack = vec![false; n];
        let mut tarjan_stack: Vec<usize> = Vec::new();
        let mut timer = 0usize;
        let mut cyclic = Vec::new();

        for start in 0..n {
            if disc[start] != usize::MAX {
                continue;
            }
            let mut call_stack: Vec<(usize, usize)> = vec![(start, 0)];
            disc[start] = timer;
            low[start] = timer;
            timer += 1;
            tarjan_stack.push(start);
            on_stack[start] = true;

            while let Some((u, edge_idx)) = call_stack.last_mut() {
                let u_val = *u;
                if *edge_idx < adj[u_val].len() {
                    let v = adj[u_val][*edge_idx];
                    *edge_idx += 1;
                    if disc[v] == usize::MAX {
                        disc[v] = timer;
                        low[v] = timer;
                        timer += 1;
                        tarjan_stack.push(v);
                        on_stack[v] = true;
                        call_stack.push((v, 0));
                    } else if on_stack[v] {
                        low[u_val] = low[u_val].min(disc[v]);
                    }
                } else {
                    if low[u_val] == disc[u_val] {
                        let mut scc = Vec::new();
                        while let Some(w) = tarjan_stack.pop() {
                            on_stack[w] = false;
                            scc.push(w);
                            if w == u_val {
                                break;
                            }
                        }
                        let is_cycle =
                            scc.len() >= 2 || (scc.len() == 1 && adj[scc[0]].contains(&scc[0]));
                        if is_cycle {
                            for node in scc {
                                cyclic.push(pending_ids[node]);
                            }
                        }
                    }
                    call_stack.pop();
                    if let Some(&(parent, _)) = call_stack.last() {
                        low[parent] = low[parent].min(low[u_val]);
                    }
                }
            }
        }
        cyclic
    }

    fn mark_pending_iacvt(&mut self, id: CustomPropId) {
        let def = self.prop_defs.get(&id).cloned();
        let fallback = if def.is_some() {
            self.unset_for(id, def.as_ref())
        } else {
            CustomPropValue::GuaranteedInvalid
        };
        if let Some(entry) = self.winners.get_mut(&id) {
            entry.2 = true;
        }
        self.states.insert(id, SlotState::Done(fallback));
    }

    fn finalize_raw_value(
        &mut self,
        id: CustomPropId,
        raw: &str,
        def: Option<&RegisteredProperty>,
    ) -> (CustomPropValue, bool) {
        let expanded = expand_attr_in_text(raw, self.facts);
        let Some(substituted) = expanded else {
            let val = if def.is_some() {
                self.unset_for(id, def)
            } else {
                CustomPropValue::GuaranteedInvalid
            };
            return (val, true);
        };
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            if (contains_em_unit(&substituted) && d.syntax.contains_length_like())
                || substituted.to_ascii_lowercase().contains("light-dark(")
            {
                self.pending_em.push((id, substituted.clone()));
                return (CustomPropValue::Valid(substituted), false);
            }
            if let Some(typed) = self.validate_typed_custom(&d.syntax, &substituted) {
                return (CustomPropValue::Valid(typed), false);
            }
            return (self.unset_for(id, Some(d)), true);
        }
        (CustomPropValue::Valid(substituted), false)
    }

    fn lookup_custom_state(&self, name: &str) -> CustomLookup {
        let Ok(PropertyId::Custom(cid)) = PropertyId::try_from_css_name(name) else {
            return CustomLookup::Missing;
        };
        match self.states.get(&cid) {
            Some(SlotState::Pending { .. }) => CustomLookup::Pending,
            Some(SlotState::Done(CustomPropValue::Valid(s))) => CustomLookup::Valid(s.clone()),
            Some(SlotState::Done(CustomPropValue::GuaranteedInvalid)) => {
                CustomLookup::GuaranteedInvalid
            }
            None => CustomLookup::Missing,
        }
    }

    fn initial_for(&self, def: Option<&RegisteredProperty>) -> CustomPropValue {
        match def.and_then(|d| d.initial_value.as_ref()) {
            Some(init) => {
                if let Some(d) = def
                    && d.syntax != PropertySyntax::Universal
                {
                    return match self.validate_typed_custom(&d.syntax, init) {
                        Some(norm) => CustomPropValue::Valid(norm),
                        None => CustomPropValue::GuaranteedInvalid,
                    };
                }
                CustomPropValue::Valid(init.clone())
            }
            None => CustomPropValue::GuaranteedInvalid,
        }
    }

    fn inherit_for(
        &self,
        id: CustomPropId,
        def: Option<&RegisteredProperty>,
        explicit_inherit: bool,
    ) -> CustomPropValue {
        if explicit_inherit
            && let Some(parent) = self.parent_style
            && let Some(ref slots) = parent.slots
            && let Some(val) = slots.values.get(&id)
        {
            return val.clone();
        }
        if let Some(ref inherited_props) = self.inherited.custom_props
            && let Some(val) = inherited_props.values.get(&id)
        {
            return val.clone();
        }
        if let Some(theme_raw) = self.env.theme_vars.get(id) {
            return CustomPropValue::Valid(theme_raw.to_owned());
        }
        self.initial_for(def)
    }

    fn unset_for(&self, id: CustomPropId, def: Option<&RegisteredProperty>) -> CustomPropValue {
        if let Some(d) = def
            && !d.inherits
        {
            return self.initial_for(Some(d));
        }
        self.inherit_for(id, def, false)
    }

    fn validate_typed_custom(&self, syntax: &PropertySyntax, raw: &str) -> Option<String> {
        let calc = CalcContext {
            root_font_size_px: self.env.scaled_root_font_size().to_f64_px(),
            elem_font_size_px: self.env.scaled_root_font_size().to_f64_px(),
            viewport_width_px: self.env.viewport_width.to_f64_px(),
            viewport_height_px: self.env.viewport_height.to_f64_px(),
            text_scale: self.env.text_scale.to_f64(),
            scale_absolute_lengths: false,
            percent_basis_px: None,
        };
        let color_ctx = ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(self.inherited.color),
            system_colors: self.env.system_colors,
            used_color_scheme: super::resolve_reset::compute_used_color_scheme(
                self.inherited.color_scheme.as_deref(),
                self.env.color_scheme,
            ),
            calc,
        };
        validate_syntax_value(syntax, raw, &calc, &color_ctx)
    }

    pub(crate) fn finalize_em_typed(&mut self, calc: &CalcContext, color_ctx: &ColorEvalCtx) {
        let pending = std::mem::take(&mut self.pending_em);
        for (id, raw) in pending {
            if let Some(def) = self.prop_defs.get(&id) {
                let next = match validate_syntax_value(&def.syntax, &raw, calc, color_ctx) {
                    Some(norm) => CustomPropValue::Valid(norm),
                    None => {
                        if let Some(entry) = self.winners.get_mut(&id) {
                            entry.2 = true;
                        }
                        self.unset_for(id, Some(def))
                    }
                };
                self.states.insert(id, SlotState::Done(next));
            }
        }
    }

    /// 供标准属性 `var()` 代换查表：区分已定义合法值、已定义但 GI 与完全缺失。
    pub(crate) fn lookup_for_var(&self, name: &str) -> VarLookup {
        let Ok(PropertyId::Custom(id)) = PropertyId::try_from_css_name(name) else {
            return VarLookup::Missing;
        };
        match self.states.get(&id) {
            Some(SlotState::Done(CustomPropValue::Valid(s))) => VarLookup::Valid(s.clone()),
            Some(SlotState::Done(CustomPropValue::GuaranteedInvalid))
            | Some(SlotState::Pending { .. }) => VarLookup::GuaranteedInvalid,
            None => VarLookup::Missing,
        }
    }

    pub(crate) fn commit_into_style(
        &self,
        style: &mut ComputedStyle,
        traces: &mut BTreeMap<String, PropertyTrace>,
        record_trace: bool,
    ) {
        let mut reg_map = BTreeMap::new();
        let mut inherited_reg_map = BTreeMap::new();
        let mut custom_map = BTreeMap::new();
        for (&id, state) in &self.states {
            let SlotState::Done(val) = state else {
                continue;
            };
            if let Some(def) = self.prop_defs.get(&id) {
                reg_map.insert(id, val.clone());
                if def.inherits {
                    inherited_reg_map.insert(id, val.clone());
                }
            } else {
                custom_map.insert(id, val.clone());
            }
            if record_trace && let Some((winner, matched, iacvt)) = self.winners.get(&id) {
                traces.insert(
                    id.as_str().to_owned(),
                    PropertyTrace {
                        value: val.as_valid().unwrap_or("").trim().to_owned(),
                        winner: winner.clone(),
                        matched: matched.clone(),
                        invalid_at_computed_value_time: *iacvt,
                    },
                );
            }
        }
        if !reg_map.is_empty() {
            style.slots = Some(Arc::new(RegisteredProps { values: reg_map }));
        }
        if !inherited_reg_map.is_empty() {
            style.inherited_registered = Some(Arc::new(inherited_reg_map));
        }
        if !custom_map.is_empty() {
            style.custom = Some(Arc::new(CustomProps { values: custom_map }));
        }
    }
}

enum StepOutcome {
    StillWaiting,
    Reduced { next_raw: String, next_steps: usize },
    Invalid,
}

enum CustomLookup {
    Pending,
    Valid(String),
    GuaranteedInvalid,
    Missing,
}

pub(crate) enum VarLookup {
    Valid(String),
    GuaranteedInvalid,
    Missing,
}

fn contains_var_call_ascii(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len().saturating_sub(3) {
        if bytes[i].eq_ignore_ascii_case(&b'v')
            && bytes[i + 1].eq_ignore_ascii_case(&b'a')
            && bytes[i + 2].eq_ignore_ascii_case(&b'r')
            && bytes[i + 3] == b'('
        {
            return true;
        }
    }
    false
}

/// 统一复解析代换后的声明值：要求恰好产出单条声明且不携带 `!important`（防止 `var()` 注入 `;` 或 `!important`）。
pub(crate) fn reparse_substituted_value(prop_name: &str, substituted: &str) -> Option<CssValue> {
    let decl_str = format!("{prop_name}: {substituted}");
    let parsed = parse_inline_style(&decl_str).ok()?;
    if parsed.len() != 1 {
        return None;
    }
    let decl = parsed.into_iter().next()?;
    if decl.important {
        return None;
    }
    Some(decl.value)
}

/// 在保留 CSS 记号边界的前提下拼接代换文本：若相邻非空白记号直接拼接会被词法器合并为
/// 单一新记号（例如 `10` + `px` -> `10px`），插入空注释 `/**/` 保持记号独立。
pub(crate) fn push_token_safe(
    out: &mut String,
    prev_tok: Option<&CssToken>,
    replacement: &str,
    next_tok: Option<&CssToken>,
) {
    let rep_tokens = tokenize(replacement).ok();
    let rep_first = rep_tokens
        .as_ref()
        .and_then(|ts| ts.first())
        .map(|t| &t.token);
    let rep_last = rep_tokens
        .as_ref()
        .and_then(|ts| ts.last())
        .map(|t| &t.token);

    if let (Some(prev), Some(first)) = (prev_tok, rep_first)
        && needs_css_comment_separator(prev, first)
    {
        out.push_str("/**/");
    }
    out.push_str(replacement);
    if let (Some(last), Some(next)) = (rep_last, next_tok)
        && needs_css_comment_separator(last, next)
    {
        out.push_str("/**/");
    }
}

/// 判定两个紧邻 CSS 记号直接文本拼接时是否会发生记号黏连（CSS Syntax 3 序列化分隔表）。
fn needs_css_comment_separator(left: &CssToken, right: &CssToken) -> bool {
    if matches!(left, CssToken::Whitespace) || matches!(right, CssToken::Whitespace) {
        return false;
    }
    // 仅当左侧记号结尾为可继续吸纳后续字符的词法态（标识符/数字/带单位量/井号/at-keyword）时，
    // 紧邻右侧词法记号才可能黏连；`Function` 结尾为 `(`、`Url` 结尾为 `)`、`Percentage` 结尾为 `%`，不会吸纳后续记号。
    let left_word_like = matches!(
        left,
        CssToken::Ident(_)
            | CssToken::Hash { .. }
            | CssToken::Number { .. }
            | CssToken::Dimension { .. }
            | CssToken::AtKeyword(_)
    );
    let right_merges_with_word = matches!(
        right,
        CssToken::Ident(_)
            | CssToken::Function(_)
            | CssToken::Url(_)
            | CssToken::Number { .. }
            | CssToken::Dimension { .. }
            | CssToken::Percentage { .. }
            | CssToken::LeftParen
            | CssToken::Delim('-' | '+' | '.' | '%')
    );
    if left_word_like && right_merges_with_word {
        return true;
    }
    matches!(
        (left, right),
        (CssToken::Delim('#'), CssToken::Ident(_))
            | (CssToken::Delim('@'), CssToken::Ident(_))
            | (CssToken::Delim('/'), CssToken::Delim('*'))
            | (CssToken::Delim('<'), CssToken::Delim('!'))
            | (CssToken::Delim('-'), CssToken::Delim('-'))
            | (
                CssToken::Delim('-'),
                CssToken::Ident(_) | CssToken::Number { .. } | CssToken::Dimension { .. }
            )
            | (
                CssToken::Delim('+'),
                CssToken::Number { .. } | CssToken::Dimension { .. }
            )
            | (
                CssToken::Delim('.'),
                CssToken::Number { .. } | CssToken::Dimension { .. }
            )
            | (CssToken::Delim('!'), CssToken::Ident(_))
    )
}

/// 转义任意文本为合法 CSS 双引号字符串字面量（含 `\n`、`\r`、`\x0c`、`\0`）。
pub(crate) fn escape_css_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\a "),
            '\r' => out.push_str("\\d "),
            '\u{000C}' => out.push_str("\\c "),
            '\0' => out.push_str("\\fffd "),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// 解析 `attr(<name> [string]? [, <fallback>]?)` 并产出对应的 CSS 字符串文本。
pub(crate) fn eval_attr_tokens_to_css_string(
    src: &str,
    inner: &[SpannedToken],
    facts: &Facts,
) -> Option<String> {
    let mut i = 0;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let CssToken::Ident(attr_name) = &inner.get(i)?.token else {
        return None;
    };
    i += 1;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    // 可选 `string` 类型标记
    if let Some(SpannedToken {
        token: CssToken::Ident(ty),
        ..
    }) = inner.get(i)
        && ty.eq_ignore_ascii_case("string")
    {
        i += 1;
        while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
            i += 1;
        }
    }
    let fallback_raw = if i < inner.len() {
        if !matches!(inner[i].token, CssToken::Comma) {
            return None;
        }
        let after_comma = inner[i].span.offset + inner[i].span.len;
        let end = inner
            .last()
            .map(|t| t.span.offset + t.span.len)
            .unwrap_or(after_comma);
        Some(src[after_comma..end].trim())
    } else {
        None
    };

    if let Some(attr_val) = facts.subject().and_then(|n| n.attr(attr_name)) {
        return Some(escape_css_string_literal(attr_val));
    }
    if let Some(fb) = fallback_raw {
        if fb.is_empty() {
            return Some("\"\"".to_owned());
        }
        return Some(fb.to_owned());
    }
    Some("\"\"".to_owned())
}

fn expand_attr_in_text(input: &str, facts: &Facts) -> Option<String> {
    if !input.to_ascii_lowercase().contains("attr(") {
        return Some(input.to_owned());
    }
    let tokens = tokenize(input).ok()?;
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let close_idx = find_matching_paren(&tokens, i)?;
            let inner = &tokens[i + 1..close_idx];
            if let Some(rep) = eval_attr_tokens_to_css_string(input, inner, facts) {
                out.push_str(&rep);
                i = close_idx + 1;
                continue;
            }
        }
        out.push_str(&input[tok.span.offset..tok.span.offset + tok.span.len]);
        i += 1;
    }
    Some(out)
}

fn find_matching_paren(tokens: &[SpannedToken], func_idx: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = func_idx + 1;
    while i < tokens.len() {
        match tokens[i].token {
            CssToken::Function(_) | CssToken::LeftParen => depth += 1,
            CssToken::RightParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_var_args<'a>(src: &'a str, inner: &[SpannedToken]) -> Option<(String, Option<&'a str>)> {
    let mut i = 0;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let CssToken::Ident(name) = &inner.get(i)?.token else {
        return None;
    };
    if !PropertyId::is_valid_custom_name(name) {
        return None;
    }
    i += 1;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    if i >= inner.len() {
        return Some((name.clone(), None));
    }
    if !matches!(inner[i].token, CssToken::Comma) {
        return None;
    }
    let after_comma = inner[i].span.offset + inner[i].span.len;
    let end = inner
        .last()
        .map(|t| t.span.offset + t.span.len)
        .unwrap_or(after_comma);
    Some((name.clone(), Some(&src[after_comma..end])))
}

fn contains_em_unit(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i].eq_ignore_ascii_case(&b'e')
            && bytes[i + 1].eq_ignore_ascii_case(&b'm')
            && i > 0
            && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.')
            && (i + 2 == bytes.len() || !bytes[i + 2].is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}

fn validate_syntax_value(
    syntax: &PropertySyntax,
    raw: &str,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    if *syntax == PropertySyntax::Universal {
        return Some(raw.to_owned());
    }
    let val = reparse_substituted_value("--p", raw)?;
    // 先按统一 CSS Properties & Values 1 语法校验（覆盖 <string>/<url>/<image>/<custom-ident>/
    // <resolution>/<transform-function>/<transform-list>/+/ # 等全部类型，绝不静默放行）。
    if !matches_public_syntax_runtime(syntax, &val, raw) {
        return None;
    }
    format_validated_syntax_value(syntax, &val, raw, calc, color_ctx)
}

fn format_validated_syntax_value(
    syntax: &PropertySyntax,
    val: &CssValue,
    raw: &str,
    calc: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<String> {
    match syntax {
        PropertySyntax::Universal => Some(raw.to_owned()),
        PropertySyntax::Length => {
            let px = eval_css_qty(val, calc)?.to_px()?;
            Some(format_css_px(px))
        }
        PropertySyntax::Percentage => match eval_css_qty(val, calc)? {
            EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
            _ => None,
        },
        PropertySyntax::LengthPercentage => match eval_css_qty(val, calc)? {
            EvalQty::Px(px) => Some(format_css_px(px)),
            EvalQty::Number(0.0) => Some("0px".to_owned()),
            EvalQty::Percent(p) => Some(format!("{}%", format_css_number(p))),
            EvalQty::PxPercent { .. } | EvalQty::DeferredMath(_) => Some(raw.trim().to_owned()),
            _ => None,
        },
        PropertySyntax::Color => {
            let c = eval_css_color(val, color_ctx)?;
            Some(c.to_css_string())
        }
        PropertySyntax::Number => {
            let n = eval_css_qty(val, calc)?.to_number()?;
            Some(format_css_number(n))
        }
        PropertySyntax::Integer => match val {
            CssValue::Number(n) if n.is_finite() && n.fract() == 0.0 => {
                Some((*n as i64).to_string())
            }
            CssValue::Calc(_) => {
                let n = eval_css_qty(val, calc)?.to_number()?;
                Some(css_round_to_i32(n)?.to_string())
            }
            _ => None,
        },
        PropertySyntax::Angle => {
            let d = eval_css_qty(val, calc)?.to_deg()?;
            Some(format!("{}deg", format_css_number(d.to_f64_deg())))
        }
        PropertySyntax::Time => {
            let ms = eval_css_qty(val, calc)?.to_ms()?;
            Some(format!(
                "{}s",
                format_css_number(f64::from(ms.millis()) / 1000.0)
            ))
        }
        PropertySyntax::Union(branches) => branches.iter().find_map(|b| {
            if matches_public_syntax_runtime(b, val, raw) {
                format_validated_syntax_value(b, val, raw, calc, color_ctx)
            } else {
                None
            }
        }),
        PropertySyntax::Resolution
        | PropertySyntax::CustomIdent
        | PropertySyntax::StringVal
        | PropertySyntax::Url
        | PropertySyntax::Image
        | PropertySyntax::TransformFunction
        | PropertySyntax::TransformList
        | PropertySyntax::Ident(_)
        | PropertySyntax::Multiplier(_, _) => Some(raw.trim().to_owned()),
    }
}

/// 优先求值 `direction` 并同时返回追踪记录（供 Pass 0 写入 `ResolveTrace` 且遵守 `strict_theme_tokens`）。
pub(crate) fn resolve_direction(
    cands: &[RawCandidate],
    custom: &CustomResolver<'_>,
    inherited: &Inherited,
    env: &Environment,
    record_trace: bool,
) -> Result<(CascadeDirection, Option<PropertyTrace>), ResolveError> {
    let Some(idx) = select_winner_index(
        cands,
        |c| c.key,
        |c| c.origin,
        |c| c.logical_layer,
        |c| match c.decl.value {
            Value::Wide(kw) => Some(kw.to_css()),
            _ => None,
        },
    ) else {
        return Ok((inherited.direction, None));
    };
    let winner = &cands[idx];
    let val = winner.decl.value.to_css_value();
    let mut iacvt = false;
    let effective = if css_value_contains_var(&val) {
        let raw = winner
            .decl
            .value
            .raw_var_text()
            .unwrap_or_else(|| serialize_css_value_raw(&val));
        match substitute_resolved_vars_checked(&raw, custom, env.strict_theme_tokens, 0)? {
            Some(sub) => match reparse_substituted_value("direction", &sub) {
                Some(parsed_val) => parsed_val,
                None => {
                    iacvt = true;
                    CssValue::Wide(CssWideKeyword::Inherit)
                }
            },
            None => {
                iacvt = true;
                CssValue::Wide(CssWideKeyword::Inherit)
            }
        }
    } else {
        val
    };
    let dir = match effective {
        CssValue::Wide(CssWideKeyword::Initial) => CascadeDirection::Ltr,
        CssValue::Wide(CssWideKeyword::Inherit | CssWideKeyword::Unset) => inherited.direction,
        CssValue::Ident(s) if s.eq_ignore_ascii_case("rtl") => CascadeDirection::Rtl,
        CssValue::Ident(s) if s.eq_ignore_ascii_case("ltr") => CascadeDirection::Ltr,
        _ => {
            iacvt = true;
            inherited.direction
        }
    };
    let trace = record_trace.then(|| {
        let mut matched: Vec<String> = cands.iter().filter_map(|c| c.label.clone()).collect();
        matched.sort();
        matched.dedup();
        PropertyTrace {
            value: match dir {
                CascadeDirection::Ltr => "ltr".to_owned(),
                CascadeDirection::Rtl => "rtl".to_owned(),
            },
            winner: winner.label.clone(),
            matched,
            invalid_at_computed_value_time: iacvt,
        }
    });
    Ok((dir, trace))
}

/// 在标准属性或简写中执行记号级 `var()` 代换（含记号邻接安全与 `strict_theme_tokens` 严格检查）。
pub(crate) fn substitute_resolved_vars_checked(
    input: &str,
    custom: &CustomResolver<'_>,
    strict_missing: bool,
    depth: usize,
) -> Result<Option<String>, ResolveError> {
    if depth > MAX_VAR_DEPTH {
        return Err(ResolveError::EvalDepthExceeded {
            property: input.chars().take(64).collect(),
        });
    }
    if !contains_var_call_ascii(input) {
        return Ok(Some(input.to_owned()));
    }
    let Ok(tokens) = tokenize(input) else {
        return Ok(None);
    };
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(None);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(input, inner) else {
                return Ok(None);
            };
            let rep = match custom.lookup_for_var(&var_name) {
                VarLookup::Valid(val) => val,
                lookup @ (VarLookup::GuaranteedInvalid | VarLookup::Missing) => {
                    if let Some(fb_raw) = fb {
                        match substitute_resolved_vars_checked(
                            fb_raw,
                            custom,
                            strict_missing,
                            depth + 1,
                        )? {
                            Some(s) => s,
                            None => return Ok(None),
                        }
                    } else {
                        if strict_missing && matches!(lookup, VarLookup::Missing) {
                            return Err(ResolveError::MissingThemeToken { name: var_name });
                        }
                        return Ok(None);
                    }
                }
            };
            let prev_tok = i
                .checked_sub(1)
                .and_then(|p| tokens.get(p))
                .map(|t| &t.token);
            let next_tok = tokens.get(close_idx + 1).map(|t| &t.token);
            push_token_safe(&mut out, prev_tok, &rep, next_tok);
            if out.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded { property: var_name });
            }
            i = close_idx + 1;
            continue;
        }
        out.push_str(&input[tok.span.offset..tok.span.offset + tok.span.len]);
        i += 1;
    }
    Ok(Some(out))
}
