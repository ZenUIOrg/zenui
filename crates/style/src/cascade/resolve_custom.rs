//! 自定义属性（`--*`）求值、确定性活跃依赖图 + Tarjan SCC 循环检测、`var()`/`attr()` 代换与 `direction` 优先求值。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::CssWideKeyword;

use super::Origin;
use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited, RegisteredProps};
use super::facts::{Environment, Facts, ResolveError};
use super::property::{CustomPropId, PropertyId};
use super::property_syntax::{
    contains_font_relative_unit, contains_light_dark_fn, contains_text_scaled_unit,
    validate_syntax_value,
};
use super::resolve::{
    MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PropertyTrace, RawCandidate, select_winner_index,
};
use super::resolve_var::{
    TokenSafeWriter, expand_attr_in_text, extract_active_referenced_custom_ids,
    extract_referenced_custom_ids, find_matching_paren, has_real_var_token,
    parse_single_wide_keyword, split_var_args,
};
pub(crate) use super::resolve_var::{
    escape_css_string_literal, reparse_substituted_value, resolve_direction,
    substitute_resolved_vars_checked, substitute_resolved_vars_for_font_size,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::shorthand::serialize_css_value_raw;
use super::value::Value;

#[derive(Clone, Debug)]
enum SlotState {
    Pending {
        raw: String,
        def: Option<RegisteredProperty>,
        steps: usize,
        from_theme: bool,
        saw_text_scaled: bool,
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
    winner_layers: BTreeMap<CustomPropId, (Origin, u32)>,
    /// 每个参与求值的自定义属性当前的原始胜出源文本 `(raw, from_theme)`（回退为空/关键字时移除）。
    winning_source_raw: BTreeMap<CustomPropId, (String, bool)>,
    missing_theme_causes: BTreeMap<CustomPropId, String>,
    /// 需要按最终 `color-scheme` 重算的已注册自定义属性 ID 集合（仅存 ID，绝不缓存过期串）。
    deferred_color_scheme: BTreeSet<CustomPropId>,
    /// 需要按最终 `font-size` 重算的已注册自定义属性 ID 集合（仅存 ID，绝不缓存过期串）。
    deferred_font_rel: BTreeSet<CustomPropId>,
    /// 已包含系统 `text_scale` 缩放的自定义属性 ID 集合（防止 `font-size: var(--fs)` 二次缩放）。
    text_scaled_ids: BTreeSet<CustomPropId>,
    font_size_finalized: bool,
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
        let mut text_scaled_ids = BTreeSet::new();
        if let Some(ref inherited_scaled) = inherited.text_scaled_custom {
            text_scaled_ids.extend(inherited_scaled.iter().copied());
        }
        Self {
            prop_defs,
            raw_custom,
            facts,
            inherited,
            parent_style,
            env,
            states: BTreeMap::new(),
            winners: BTreeMap::new(),
            winner_layers: BTreeMap::new(),
            winning_source_raw: BTreeMap::new(),
            missing_theme_causes: BTreeMap::new(),
            deferred_color_scheme: BTreeSet::new(),
            deferred_font_rel: BTreeSet::new(),
            text_scaled_ids,
            font_size_finalized: false,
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
            self.seed_one(id, None, false)?;
        }

        // 2. 固定点迭代：DAG 归约 + Tarjan SCC 循环消除。
        self.run_reduction_fixpoint(None, None)
    }

    fn run_reduction_fixpoint(
        &mut self,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<(), ResolveError> {
        let max_rounds = self.states.len().saturating_add(4);
        for _ in 0..max_rounds {
            self.reduce_pending_dag(override_calc, override_color)?;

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
                for id in pending_ids {
                    let from_theme = matches!(
                        self.states.get(&id),
                        Some(SlotState::Pending {
                            from_theme: true,
                            ..
                        })
                    );
                    self.mark_pending_iacvt(id, from_theme);
                }
                break;
            }
            for id in cyclic {
                let from_theme = matches!(
                    self.states.get(&id),
                    Some(SlotState::Pending {
                        from_theme: true,
                        ..
                    })
                );
                self.mark_pending_iacvt(id, from_theme);
            }
        }
        Ok(())
    }

    fn seed_one(
        &mut self,
        id: CustomPropId,
        max_ll_exclusive: Option<u32>,
        only_base: bool,
    ) -> Result<(), ResolveError> {
        let def = self.prop_defs.get(&id).cloned();
        let filtered: Vec<RawCandidate> = self
            .raw_custom
            .get(&id)
            .map(|list| {
                list.iter()
                    .filter(|c| {
                        max_ll_exclusive.is_none_or(|lim| c.logical_layer < lim)
                            && (!only_base || c.origin == Origin::Base)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let win_idx = select_winner_index(
            &filtered,
            |c| c.key,
            |c| c.origin,
            |c| c.logical_layer,
            |c| match c.decl.value {
                Value::Wide(kw) => Some(kw.to_css()),
                _ => None,
            },
        );

        let mut iacvt = false;
        self.deferred_color_scheme.remove(&id);
        self.deferred_font_rel.remove(&id);
        let state = if let Some(idx) = win_idx {
            let winner = &filtered[idx];
            self.winner_layers
                .insert(id, (winner.origin, winner.logical_layer));
            match winner.decl.value {
                Value::Wide(kw) => {
                    self.winning_source_raw.remove(&id);
                    let val = match kw.to_css() {
                        CssWideKeyword::Initial => {
                            self.text_scaled_ids.remove(&id);
                            self.initial_for(def.as_ref())
                        }
                        CssWideKeyword::Inherit => {
                            self.sync_inherited_text_scaled(id, true);
                            self.inherit_for(id, def.as_ref(), true)
                        }
                        CssWideKeyword::Unset
                        | CssWideKeyword::Revert
                        | CssWideKeyword::RevertLayer => {
                            if def.as_ref().is_some_and(|d| !d.inherits) {
                                self.text_scaled_ids.remove(&id);
                            } else {
                                self.sync_inherited_text_scaled(id, false);
                            }
                            self.unset_for(id, def.as_ref())
                        }
                    };
                    SlotState::Done(val)
                }
                Value::Empty => {
                    self.winning_source_raw.remove(&id);
                    self.text_scaled_ids.remove(&id);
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
                    self.winning_source_raw.insert(id, (raw.clone(), false));
                    if has_real_var_token(&raw) {
                        SlotState::Pending {
                            raw,
                            def: def.clone(),
                            steps: 0,
                            from_theme: false,
                            saw_text_scaled: false,
                        }
                    } else {
                        let (val, failed) = self.finalize_raw_value(
                            id,
                            &raw,
                            def.as_ref(),
                            None,
                            None,
                            false,
                            false,
                        );
                        iacvt = failed;
                        SlotState::Done(val)
                    }
                }
            }
        } else {
            // 若元素无获胜声明但从 `ThemeVars` 继承主题变量，统一纳入同一归约与 `@property` 校验流水线。
            let inherited_overrides = self
                .inherited
                .custom_props
                .as_ref()
                .is_some_and(|p| p.values.contains_key(&id));
            let inherits_allowed = def.as_ref().is_none_or(|d| d.inherits);
            if !inherited_overrides
                && inherits_allowed
                && let Some(theme_raw) = self.env.theme_vars.get(id)
            {
                self.winning_source_raw
                    .insert(id, (theme_raw.to_owned(), true));
                if has_real_var_token(theme_raw) {
                    SlotState::Pending {
                        raw: theme_raw.to_owned(),
                        def: def.clone(),
                        steps: 0,
                        from_theme: true,
                        saw_text_scaled: false,
                    }
                } else {
                    let (val, _) = self.finalize_raw_value(
                        id,
                        theme_raw,
                        def.as_ref(),
                        None,
                        None,
                        true,
                        false,
                    );
                    SlotState::Done(val)
                }
            } else {
                self.winning_source_raw.remove(&id);
                if def.as_ref().is_some_and(|d| !d.inherits) {
                    self.text_scaled_ids.remove(&id);
                }
                SlotState::Done(self.unset_for(id, def.as_ref()))
            }
        };

        if let Some(list) = self.raw_custom.get(&id)
            && !self.winners.contains_key(&id)
        {
            let winner_lbl = win_idx.and_then(|i| filtered[i].label.clone());
            let mut matched: Vec<String> = list.iter().filter_map(|c| c.label.clone()).collect();
            matched.sort();
            matched.dedup();
            self.winners.insert(id, (winner_lbl, matched, iacvt));
        }
        self.states.insert(id, state);
        Ok(())
    }

    fn reduce_pending_dag(
        &mut self,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<(), ResolveError> {
        loop {
            let mut progress = false;
            let pending_ids: Vec<CustomPropId> = self
                .states
                .iter()
                .filter_map(|(&id, st)| matches!(st, SlotState::Pending { .. }).then_some(id))
                .collect();

            for id in pending_ids {
                let Some(SlotState::Pending {
                    raw,
                    def,
                    steps,
                    from_theme,
                    saw_text_scaled,
                }) = self.states.get(&id).cloned()
                else {
                    continue;
                };
                match self.reduce_one_step(id, &raw, steps, from_theme, saw_text_scaled)? {
                    StepOutcome::StillWaiting => {}
                    StepOutcome::DoneRaw(final_raw, scaled) => {
                        self.finish_substituted_custom(
                            id,
                            &final_raw,
                            def.as_ref(),
                            override_calc,
                            override_color,
                            from_theme,
                            scaled,
                        )?;
                        progress = true;
                    }
                    StepOutcome::Reduced {
                        next_raw,
                        next_steps,
                        saw_text_scaled: next_scaled,
                    } => {
                        if has_real_var_token(&next_raw) {
                            self.states.insert(
                                id,
                                SlotState::Pending {
                                    raw: next_raw,
                                    def,
                                    steps: next_steps,
                                    from_theme,
                                    saw_text_scaled: next_scaled,
                                },
                            );
                        } else {
                            self.finish_substituted_custom(
                                id,
                                &next_raw,
                                def.as_ref(),
                                override_calc,
                                override_color,
                                from_theme,
                                next_scaled,
                            )?;
                        }
                        progress = true;
                    }
                    StepOutcome::MissingTheme(missing_name) => {
                        self.missing_theme_causes.insert(id, missing_name);
                        self.mark_pending_iacvt(id, from_theme);
                        progress = true;
                    }
                    StepOutcome::Invalid => {
                        self.mark_pending_iacvt(id, from_theme);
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

    #[allow(clippy::too_many_arguments)]
    fn finish_substituted_custom(
        &mut self,
        id: CustomPropId,
        next_raw: &str,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
        from_theme: bool,
        saw_text_scaled: bool,
    ) -> Result<(), ResolveError> {
        if let Some(kw) = parse_single_wide_keyword(next_raw) {
            self.deferred_color_scheme.remove(&id);
            self.deferred_font_rel.remove(&id);
            match kw {
                CssWideKeyword::Initial => {
                    self.winning_source_raw.remove(&id);
                    self.text_scaled_ids.remove(&id);
                    self.states
                        .insert(id, SlotState::Done(self.initial_for(def)));
                    return Ok(());
                }
                CssWideKeyword::Inherit => {
                    self.winning_source_raw.remove(&id);
                    self.sync_inherited_text_scaled(id, true);
                    self.states
                        .insert(id, SlotState::Done(self.inherit_for(id, def, true)));
                    return Ok(());
                }
                CssWideKeyword::Unset => {
                    self.winning_source_raw.remove(&id);
                    if def.is_some_and(|d| !d.inherits) {
                        self.text_scaled_ids.remove(&id);
                    } else {
                        self.sync_inherited_text_scaled(id, false);
                    }
                    self.states
                        .insert(id, SlotState::Done(self.unset_for(id, def)));
                    return Ok(());
                }
                CssWideKeyword::RevertLayer => {
                    if let Some((_, win_ll)) = self.winner_layers.get(&id).copied() {
                        self.seed_one(id, Some(win_ll), false)?;
                        return Ok(());
                    }
                    self.winning_source_raw.remove(&id);
                    self.text_scaled_ids.remove(&id);
                    self.states
                        .insert(id, SlotState::Done(self.unset_for(id, def)));
                    return Ok(());
                }
                CssWideKeyword::Revert => {
                    if let Some((origin, _)) = self.winner_layers.get(&id).copied() {
                        if origin == Origin::Base {
                            self.winning_source_raw.remove(&id);
                            self.text_scaled_ids.remove(&id);
                            self.states
                                .insert(id, SlotState::Done(self.unset_for(id, def)));
                        } else {
                            self.seed_one(id, None, true)?;
                        }
                        return Ok(());
                    }
                    self.winning_source_raw.remove(&id);
                    self.text_scaled_ids.remove(&id);
                    self.states
                        .insert(id, SlotState::Done(self.unset_for(id, def)));
                    return Ok(());
                }
            }
        }
        let (val, failed) = self.finalize_raw_value(
            id,
            next_raw,
            def,
            override_calc,
            override_color,
            from_theme,
            saw_text_scaled,
        );
        if failed && let Some(entry) = self.winners.get_mut(&id) {
            entry.2 = true;
        }
        self.states.insert(id, SlotState::Done(val));
        Ok(())
    }

    fn reduce_one_step(
        &self,
        owner: CustomPropId,
        raw: &str,
        steps: usize,
        from_theme: bool,
        mut saw_text_scaled: bool,
    ) -> Result<StepOutcome, ResolveError> {
        let Ok(tokens) = tokenize(raw) else {
            return Ok(StepOutcome::Invalid);
        };
        let mut writer = TokenSafeWriter::with_capacity(raw.len());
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
                        let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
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
                        if self.is_already_text_scaled(&var_name) {
                            saw_text_scaled = true;
                        }
                        writer.push_substituted(&rep);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return Err(ResolveError::EvalDepthExceeded {
                                property: owner.as_str().to_owned(),
                            });
                        }
                        changed = true;
                        i = close_idx + 1;
                        continue;
                    }
                    CustomLookup::GuaranteedInvalid | CustomLookup::Missing(_) => {
                        if let Some(fb_raw) = fallback_slice {
                            let next_step = steps.saturating_add(1);
                            if next_step > MAX_VAR_DEPTH {
                                return Err(ResolveError::EvalDepthExceeded {
                                    property: owner.as_str().to_owned(),
                                });
                            }
                            max_steps = max_steps.max(next_step);
                            writer.push_substituted(fb_raw);
                            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                                return Err(ResolveError::EvalDepthExceeded {
                                    property: owner.as_str().to_owned(),
                                });
                            }
                            changed = true;
                            i = close_idx + 1;
                            continue;
                        }
                        if let CustomLookup::Missing(missing_name) = target_lookup {
                            if from_theme {
                                return Ok(StepOutcome::MissingTheme(missing_name));
                            }
                            if self.env.strict_theme_tokens {
                                return Err(ResolveError::MissingThemeToken { name: missing_name });
                            }
                        }
                        return Ok(StepOutcome::Invalid);
                    }
                }
            }
            let slice = &raw[tok.span.offset..tok.span.offset + tok.span.len];
            writer.push_literal(&tok.token, slice);
            i += 1;
        }

        if changed {
            Ok(StepOutcome::Reduced {
                next_raw: writer.into_string(),
                next_steps: max_steps,
                saw_text_scaled,
            })
        } else if !has_real_var_token(writer.as_str()) {
            // 源码文本偶然包含 `var(`（例如字符串字面量或 `myvar(1)`），但无真实 `var()` 记号。
            Ok(StepOutcome::DoneRaw(writer.into_string(), saw_text_scaled))
        } else {
            Ok(StepOutcome::StillWaiting)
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

    fn mark_pending_iacvt(&mut self, id: CustomPropId, from_theme: bool) {
        let def = self.prop_defs.get(&id).cloned();
        self.text_scaled_ids.remove(&id);
        let fallback = if from_theme {
            self.initial_for(def.as_ref())
        } else if def.is_some() {
            self.unset_for(id, def.as_ref())
        } else {
            CustomPropValue::GuaranteedInvalid
        };
        if let Some(entry) = self.winners.get_mut(&id) {
            entry.2 = true;
        }
        self.states.insert(id, SlotState::Done(fallback));
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_raw_value(
        &mut self,
        id: CustomPropId,
        raw: &str,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
        from_theme: bool,
        saw_text_scaled: bool,
    ) -> (CustomPropValue, bool) {
        let fallback_on_err = |this: &Self| -> CustomPropValue {
            if from_theme {
                this.initial_for(def)
            } else if def.is_some() {
                this.unset_for(id, def)
            } else {
                CustomPropValue::GuaranteedInvalid
            }
        };
        let expanded = expand_attr_in_text(raw, self.facts);
        let Some(substituted) = expanded else {
            self.text_scaled_ids.remove(&id);
            return (fallback_on_err(self), true);
        };
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            let is_scaled = saw_text_scaled
                || (d.syntax.contains_length_like() && contains_text_scaled_unit(&substituted));
            if let (Some(calc), Some(color)) = (override_calc, override_color) {
                if !self.font_size_finalized
                    && d.syntax.contains_length_like()
                    && contains_font_relative_unit(&substituted)
                {
                    self.deferred_font_rel.insert(id);
                }
                return match validate_syntax_value(&d.syntax, &substituted, calc, color) {
                    Some(typed) => {
                        if is_scaled {
                            self.text_scaled_ids.insert(id);
                        } else {
                            self.text_scaled_ids.remove(&id);
                        }
                        (CustomPropValue::Valid(typed), false)
                    }
                    None => {
                        self.text_scaled_ids.remove(&id);
                        (fallback_on_err(self), true)
                    }
                };
            }
            // 先执行语法合法性校验，非法值立即回退（绝不将未校验脏串暴露给下游 `var()`）。
            let Some(preliminary) = self.validate_typed_custom(&d.syntax, &substituted) else {
                self.text_scaled_ids.remove(&id);
                return (fallback_on_err(self), true);
            };
            if d.syntax.contains_color_like() && contains_light_dark_fn(&substituted) {
                self.deferred_color_scheme.insert(id);
            }
            if !self.font_size_finalized
                && d.syntax.contains_length_like()
                && contains_font_relative_unit(&substituted)
            {
                self.deferred_font_rel.insert(id);
            }
            if is_scaled {
                self.text_scaled_ids.insert(id);
            } else {
                self.text_scaled_ids.remove(&id);
            }
            return (CustomPropValue::Valid(preliminary), false);
        }
        if saw_text_scaled {
            self.text_scaled_ids.insert(id);
        } else {
            self.text_scaled_ids.remove(&id);
        }
        (CustomPropValue::Valid(substituted), false)
    }

    fn sync_inherited_text_scaled(&mut self, id: CustomPropId, explicit_inherit: bool) {
        let inherited_scaled = (explicit_inherit
            && self
                .parent_style
                .and_then(|p| p.text_scaled_custom.as_ref())
                .is_some_and(|s| s.contains(&id)))
            || self
                .inherited
                .text_scaled_custom
                .as_ref()
                .is_some_and(|s| s.contains(&id));
        if inherited_scaled {
            self.text_scaled_ids.insert(id);
        } else {
            self.text_scaled_ids.remove(&id);
        }
    }

    fn lookup_custom_state(&self, name: &str) -> CustomLookup {
        let Ok(PropertyId::Custom(cid)) = PropertyId::try_from_css_name(name) else {
            return CustomLookup::Missing(name.to_owned());
        };
        if let Some(missing) = self.missing_theme_causes.get(&cid) {
            return CustomLookup::Missing(missing.clone());
        }
        match self.states.get(&cid) {
            Some(SlotState::Pending { .. }) => CustomLookup::Pending,
            Some(SlotState::Done(CustomPropValue::Valid(s))) => CustomLookup::Valid(s.clone()),
            Some(SlotState::Done(CustomPropValue::GuaranteedInvalid)) => {
                CustomLookup::GuaranteedInvalid
            }
            None => CustomLookup::Missing(name.to_owned()),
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
            return self.resolve_theme_var_fallback(id, theme_raw, def);
        }
        self.initial_for(def)
    }

    /// 将回退命中的 `ThemeVars` 条目经统一的 `var()` 别名展开与 `@property` 语法校验后返回，
    /// 避免显式 `inherit`/`unset`/IACVT 回退绕过主题别名展开或 `@property` 约束。
    fn resolve_theme_var_fallback(
        &self,
        root_id: CustomPropId,
        theme_raw: &str,
        def: Option<&RegisteredProperty>,
    ) -> CustomPropValue {
        let mut visited = BTreeSet::new();
        visited.insert(root_id);
        let Some(expanded) = self.expand_theme_var_text(theme_raw, &mut visited, 0) else {
            return if def.is_some() {
                self.initial_for(def)
            } else {
                CustomPropValue::GuaranteedInvalid
            };
        };
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            return match self.validate_typed_custom(&d.syntax, &expanded) {
                Some(norm) => CustomPropValue::Valid(norm),
                None => self.initial_for(Some(d)),
            };
        }
        CustomPropValue::Valid(expanded)
    }

    fn expand_theme_var_text(
        &self,
        input: &str,
        visited: &mut BTreeSet<CustomPropId>,
        depth: usize,
    ) -> Option<String> {
        if depth > MAX_VAR_DEPTH {
            return None;
        }
        if !has_real_var_token(input) {
            return Some(input.to_owned());
        }
        let tokens = tokenize(input).ok()?;
        let mut writer = TokenSafeWriter::with_capacity(input.len());
        let mut i = 0;
        while i < tokens.len() {
            let tok = &tokens[i];
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("var")
            {
                let close_idx = find_matching_paren(&tokens, i)?;
                let inner = &tokens[i + 1..close_idx];
                let (var_name, fb) = split_var_args(input, inner)?;
                let resolved = if let Ok(PropertyId::Custom(cid)) =
                    PropertyId::try_from_css_name(&var_name)
                    && !visited.contains(&cid)
                {
                    if let Some(val) = self
                        .inherited
                        .custom_props
                        .as_ref()
                        .and_then(|cp| cp.values.get(&cid))
                        .and_then(|v| v.as_valid())
                    {
                        Some(val.to_owned())
                    } else if let Some(raw_next) = self.env.theme_vars.get(cid) {
                        visited.insert(cid);
                        let res = self.expand_theme_var_text(raw_next, visited, depth + 1);
                        visited.remove(&cid);
                        res
                    } else {
                        None
                    }
                } else {
                    None
                };
                let rep = match resolved {
                    Some(v) => v,
                    None => self.expand_theme_var_text(fb?, visited, depth + 1)?,
                };
                writer.push_substituted(&rep);
                if writer.len() > MAX_VAR_EXPANDED_BYTES {
                    return None;
                }
                i = close_idx + 1;
                continue;
            }
            writer.push_literal(
                &tok.token,
                &input[tok.span.offset..tok.span.offset + tok.span.len],
            );
            i += 1;
        }
        Some(writer.into_string())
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

    /// Pass 5a 后按元素生效 `color-scheme` 最终求值含 `light-dark()` 的注册属性并重算全部下游链。
    pub(crate) fn finalize_color_scheme_typed(
        &mut self,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<(), ResolveError> {
        let roots = std::mem::take(&mut self.deferred_color_scheme);
        if roots.is_empty() {
            return Ok(());
        }
        self.re_reduce_dirty_set(&roots, calc, color_ctx, true)
    }

    /// 检测 `raw` 沿当前活跃 `var()` 边是否直接或间接依赖任一含字体相对单位的已注册属性。
    pub(crate) fn references_deferred_font_rel(&self, raw: &str) -> bool {
        if self.deferred_font_rel.is_empty() || !has_real_var_token(raw) {
            return false;
        }
        let is_valid =
            |name: &str| matches!(self.lookup_custom_state(name), CustomLookup::Valid(_));
        let mut visited: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut queue: Vec<CustomPropId> = extract_active_referenced_custom_ids(raw, &is_valid);
        while let Some(id) = queue.pop() {
            if !visited.insert(id) {
                continue;
            }
            if self.deferred_font_rel.contains(&id) {
                return true;
            }
            if let Some((src, _)) = self.winning_source_raw.get(&id) {
                queue.extend(extract_active_referenced_custom_ids(src, &is_valid));
            }
        }
        false
    }

    /// 检测 `font-size` 是否沿活跃 `var()` 边直接或间接引用了含字体相对单位（`em`/`ex`/`ch`/`cap`/`ic`/`lh`）
    /// 的已注册属性；若构成循环，将环上全部相关已注册属性回退至其初始/继承值并返回 `true`。
    pub(crate) fn detect_and_break_font_size_cycle(
        &mut self,
        font_size_raw: &str,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<bool, ResolveError> {
        if self.deferred_font_rel.is_empty() || !has_real_var_token(font_size_raw) {
            return Ok(false);
        }
        let is_valid =
            |name: &str| matches!(self.lookup_custom_state(name), CustomLookup::Valid(_));
        let mut visited: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut queue: Vec<CustomPropId> =
            extract_active_referenced_custom_ids(font_size_raw, &is_valid);
        let mut hit_deferred = BTreeSet::new();
        while let Some(id) = queue.pop() {
            if !visited.insert(id) {
                continue;
            }
            if self.deferred_font_rel.contains(&id) {
                hit_deferred.insert(id);
            }
            if let Some((raw, _)) = self.winning_source_raw.get(&id) {
                queue.extend(extract_active_referenced_custom_ids(raw, &is_valid));
            }
        }
        if hit_deferred.is_empty() {
            return Ok(false);
        }
        for &id in &hit_deferred {
            self.deferred_font_rel.remove(&id);
            self.text_scaled_ids.remove(&id);
            if let Some(def) = self.prop_defs.get(&id).cloned() {
                if let Some(entry) = self.winners.get_mut(&id) {
                    entry.2 = true;
                }
                let fb = self.unset_for(id, Some(&def));
                self.states.insert(id, SlotState::Done(fb));
            }
        }
        self.re_reduce_dirty_set(&hit_deferred, calc, color_ctx, false)?;
        Ok(true)
    }

    /// Pass 5c：按元素最终 `font-size` 绝对化全部字体相对单位注册属性并重算全部下游链。
    pub(crate) fn finalize_em_typed(
        &mut self,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<(), ResolveError> {
        self.font_size_finalized = true;
        let roots = std::mem::take(&mut self.deferred_font_rel);
        if roots.is_empty() {
            return Ok(());
        }
        self.re_reduce_dirty_set(&roots, calc, color_ctx, true)
    }

    /// 按原始 `winning_source_raw` 从头重算脏集合（`roots` 及其全部传递依赖者），
    /// 彻底消除多跳 `@property` 链上的过期中间值快照问题。
    fn re_reduce_dirty_set(
        &mut self,
        roots: &BTreeSet<CustomPropId>,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
        include_roots: bool,
    ) -> Result<(), ResolveError> {
        if roots.is_empty() {
            return Ok(());
        }
        let mut dirty: BTreeSet<CustomPropId> = if include_roots {
            roots.clone()
        } else {
            BTreeSet::new()
        };
        let mut frontier: BTreeSet<CustomPropId> = roots.clone();
        loop {
            let mut next_frontier = BTreeSet::new();
            for (&id, (raw, _)) in &self.winning_source_raw {
                if dirty.contains(&id) || (!include_roots && roots.contains(&id)) {
                    continue;
                }
                let refs = extract_referenced_custom_ids(raw);
                if refs.iter().any(|r| frontier.contains(r)) {
                    dirty.insert(id);
                    next_frontier.insert(id);
                }
            }
            if next_frontier.is_empty() {
                break;
            }
            frontier = next_frontier;
        }
        if dirty.is_empty() {
            return Ok(());
        }

        // 先对无 `var()` 的脏根直接以最新上下文求值，含 `var()` 的脏节点全部从原始 `winning_source_raw` 重新进入 Pending。
        for &id in &dirty {
            self.missing_theme_causes.remove(&id);
            self.text_scaled_ids.remove(&id);
            if let Some(entry) = self.winners.get_mut(&id) {
                entry.2 = false;
            }
            let Some((raw, from_theme)) = self.winning_source_raw.get(&id).cloned() else {
                continue;
            };
            let def = self.prop_defs.get(&id).cloned();
            if has_real_var_token(&raw) {
                self.states.insert(
                    id,
                    SlotState::Pending {
                        raw,
                        def,
                        steps: 0,
                        from_theme,
                        saw_text_scaled: false,
                    },
                );
            } else {
                let (val, failed) = self.finalize_raw_value(
                    id,
                    &raw,
                    def.as_ref(),
                    Some(calc),
                    Some(color_ctx),
                    from_theme,
                    false,
                );
                if failed && let Some(entry) = self.winners.get_mut(&id) {
                    entry.2 = true;
                }
                self.states.insert(id, SlotState::Done(val));
            }
        }
        self.run_reduction_fixpoint(Some(calc), Some(color_ctx))
    }

    pub(crate) fn is_already_text_scaled(&self, name: &str) -> bool {
        let Ok(PropertyId::Custom(id)) = PropertyId::try_from_css_name(name) else {
            return false;
        };
        self.text_scaled_ids.contains(&id)
    }

    /// 供标准属性 `var()` 代换查表：区分已定义合法值、已定义但 GI 与完全缺失（含嵌套缺失主题令牌）。
    pub(crate) fn lookup_for_var(&self, name: &str) -> VarLookup {
        let Ok(PropertyId::Custom(id)) = PropertyId::try_from_css_name(name) else {
            return VarLookup::Missing(name.to_owned());
        };
        if let Some(missing) = self.missing_theme_causes.get(&id) {
            return VarLookup::Missing(missing.clone());
        }
        match self.states.get(&id) {
            Some(SlotState::Done(CustomPropValue::Valid(s))) => VarLookup::Valid(s.clone()),
            Some(SlotState::Done(CustomPropValue::GuaranteedInvalid))
            | Some(SlotState::Pending { .. }) => VarLookup::GuaranteedInvalid,
            None => VarLookup::Missing(name.to_owned()),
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
        if !self.text_scaled_ids.is_empty() {
            style.text_scaled_custom = Some(Arc::new(self.text_scaled_ids.clone()));
        }
    }
}

enum StepOutcome {
    StillWaiting,
    DoneRaw(String, bool),
    Reduced {
        next_raw: String,
        next_steps: usize,
        saw_text_scaled: bool,
    },
    MissingTheme(String),
    Invalid,
}

enum CustomLookup {
    Pending,
    Valid(String),
    GuaranteedInvalid,
    Missing(String),
}

pub(crate) enum VarLookup {
    Valid(String),
    GuaranteedInvalid,
    Missing(String),
}
