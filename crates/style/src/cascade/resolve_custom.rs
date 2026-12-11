//! 自定义属性（`--*`）求值、确定性活跃依赖图 + Tarjan SCC 循环检测、`var()`/`attr()` 代换与 `direction` 优先求值。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::CssWideKeyword;

use super::Origin;
use super::calc_eval::{CalcContext, computed_line_height_px};
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited, RegisteredProps};
use super::facts::{Environment, Facts, ResolveError};
use super::property::{CustomPropId, PropertyId};
use super::property_syntax::{
    contains_font_relative_unit, contains_lh_unit, contains_light_dark_fn, validate_syntax_value,
};
use super::resolve::{
    MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PropertyTrace, RawCandidate, select_winner_index,
};
use super::resolve_var::{
    TokenSafeWriter, expand_attr_in_text, extract_active_referenced_custom_ids,
    extract_referenced_custom_ids, extract_top_level_var_targets, find_matching_paren,
    has_real_var_token, parse_single_wide_keyword, split_var_args, tarjan_cyclic_nodes,
    unscale_px_tokens,
};
pub(crate) use super::resolve_var::{
    escape_css_string_literal, reparse_substituted_value, resolve_direction,
    substitute_resolved_vars_checked, substitute_resolved_vars_for_font_size,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::shorthand::serialize_css_value_raw;
use super::types::{ColorSchemePref, FixedPx};
use super::value::Value;

#[derive(Clone, Debug)]
enum SlotState {
    Pending {
        raw: String,
        def: Option<RegisteredProperty>,
        steps: usize,
        from_theme: bool,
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
    /// 需要按最终 `font-size` 重算的已注册自定义属性 ID 集合（`em`/`ex`/`ch`/`cap`/`ic`）。
    deferred_font_rel: BTreeSet<CustomPropId>,
    /// 需要按最终 `line-height` 重算的已注册自定义属性 ID 集合（含 `lh`）。
    deferred_lh_rel: BTreeSet<CustomPropId>,
    /// 当 `text_scale != 1.0` 时，保存需供 `font-size` 使用的预去缩放自定义属性字体轨道串。
    font_size_custom_unscaled: BTreeMap<CustomPropId, String>,
    font_size_finalized: bool,
    line_height_finalized: bool,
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
        let font_size_custom_unscaled = inherited
            .font_size_custom_unscaled
            .as_deref()
            .cloned()
            .unwrap_or_default();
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
            deferred_lh_rel: BTreeSet::new(),
            font_size_custom_unscaled,
            font_size_finalized: false,
            line_height_finalized: false,
        }
    }

    fn needs_text_scale_track(&self) -> bool {
        let s = self.env.text_scale.to_f64();
        s.is_finite() && s > 0.0 && (s - 1.0).abs() > 1e-9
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
        let mut pending_set: BTreeSet<CustomPropId> = self
            .states
            .iter()
            .filter_map(|(&id, st)| matches!(st, SlotState::Pending { .. }).then_some(id))
            .collect();
        if pending_set.is_empty() {
            return Ok(());
        }

        let mut waiters: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        let mut ready: VecDeque<CustomPropId> = VecDeque::new();
        let mut in_queue: BTreeSet<CustomPropId> = BTreeSet::new();

        let initial_pending: Vec<CustomPropId> = pending_set.iter().copied().collect();
        for id in initial_pending {
            self.enqueue_or_wait_pending(id, &pending_set, &mut waiters, &mut ready, &mut in_queue);
        }

        while !pending_set.is_empty() {
            while let Some(id) = ready.pop_front() {
                in_queue.remove(&id);
                let Some(SlotState::Pending {
                    raw,
                    def,
                    steps,
                    from_theme,
                }) = self.states.get(&id).cloned()
                else {
                    pending_set.remove(&id);
                    continue;
                };
                match self.reduce_one_step(id, &raw, steps, from_theme)? {
                    StepOutcome::StillWaiting => {
                        self.enqueue_or_wait_pending(
                            id,
                            &pending_set,
                            &mut waiters,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    StepOutcome::DoneRaw(final_raw) => {
                        self.finish_substituted_custom(
                            id,
                            &final_raw,
                            def.as_ref(),
                            override_calc,
                            override_color,
                            from_theme,
                        )?;
                        self.after_pending_step(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    StepOutcome::Reduced {
                        next_raw,
                        next_steps,
                    } => {
                        if has_real_var_token(&next_raw) {
                            self.states.insert(
                                id,
                                SlotState::Pending {
                                    raw: next_raw,
                                    def,
                                    steps: next_steps,
                                    from_theme,
                                },
                            );
                            self.enqueue_or_wait_pending(
                                id,
                                &pending_set,
                                &mut waiters,
                                &mut ready,
                                &mut in_queue,
                            );
                        } else {
                            self.finish_substituted_custom(
                                id,
                                &next_raw,
                                def.as_ref(),
                                override_calc,
                                override_color,
                                from_theme,
                            )?;
                            self.after_pending_step(
                                id,
                                &mut pending_set,
                                &mut waiters,
                                &mut ready,
                                &mut in_queue,
                            );
                        }
                    }
                    StepOutcome::MissingTheme(missing_name) => {
                        self.missing_theme_causes.insert(id, missing_name);
                        self.mark_pending_iacvt(id, from_theme);
                        self.wake_completed_pending(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    StepOutcome::Invalid => {
                        self.mark_pending_iacvt(id, from_theme);
                        self.wake_completed_pending(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                }
            }

            if pending_set.is_empty() {
                break;
            }
            let pending_ids: Vec<CustomPropId> = pending_set.iter().copied().collect();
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
                    pending_set.remove(&id);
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
                self.wake_completed_pending(
                    id,
                    &mut pending_set,
                    &mut waiters,
                    &mut ready,
                    &mut in_queue,
                );
            }
        }
        Ok(())
    }

    fn enqueue_or_wait_pending(
        &self,
        id: CustomPropId,
        pending_set: &BTreeSet<CustomPropId>,
        waiters: &mut BTreeMap<CustomPropId, Vec<CustomPropId>>,
        ready: &mut VecDeque<CustomPropId>,
        in_queue: &mut BTreeSet<CustomPropId>,
    ) {
        let Some(SlotState::Pending { raw, .. }) = self.states.get(&id) else {
            return;
        };
        let targets = extract_top_level_var_targets(raw);
        let mut can_progress_now = targets.is_empty();
        for target_id in targets {
            if pending_set.contains(&target_id) {
                waiters.entry(target_id).or_default().push(id);
            } else {
                can_progress_now = true;
            }
        }
        if can_progress_now && in_queue.insert(id) {
            ready.push_back(id);
        }
    }

    fn after_pending_step(
        &self,
        id: CustomPropId,
        pending_set: &mut BTreeSet<CustomPropId>,
        waiters: &mut BTreeMap<CustomPropId, Vec<CustomPropId>>,
        ready: &mut VecDeque<CustomPropId>,
        in_queue: &mut BTreeSet<CustomPropId>,
    ) {
        if matches!(self.states.get(&id), Some(SlotState::Pending { .. })) {
            self.enqueue_or_wait_pending(id, pending_set, waiters, ready, in_queue);
        } else {
            self.wake_completed_pending(id, pending_set, waiters, ready, in_queue);
        }
    }

    fn wake_completed_pending(
        &self,
        id: CustomPropId,
        pending_set: &mut BTreeSet<CustomPropId>,
        waiters: &mut BTreeMap<CustomPropId, Vec<CustomPropId>>,
        ready: &mut VecDeque<CustomPropId>,
        in_queue: &mut BTreeSet<CustomPropId>,
    ) {
        pending_set.remove(&id);
        if let Some(dependents) = waiters.remove(&id) {
            for dep in dependents {
                if pending_set.contains(&dep) && in_queue.insert(dep) {
                    ready.push_back(dep);
                }
            }
        }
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
        self.deferred_lh_rel.remove(&id);
        let state = if let Some(idx) = win_idx {
            let winner = &filtered[idx];
            self.winner_layers
                .insert(id, (winner.origin, winner.logical_layer));
            match winner.decl.value {
                Value::Wide(kw) => {
                    self.winning_source_raw.remove(&id);
                    let val = match kw.to_css() {
                        CssWideKeyword::Initial => {
                            self.font_size_custom_unscaled.remove(&id);
                            self.initial_for(def.as_ref())
                        }
                        CssWideKeyword::Inherit => {
                            self.sync_inherited_font_size_unscaled(id, true);
                            self.inherit_for(id, def.as_ref(), true)
                        }
                        CssWideKeyword::Unset
                        | CssWideKeyword::Revert
                        | CssWideKeyword::RevertLayer => {
                            if def.as_ref().is_some_and(|d| !d.inherits) {
                                self.font_size_custom_unscaled.remove(&id);
                            } else {
                                self.sync_inherited_font_size_unscaled(id, false);
                            }
                            self.unset_for(id, def.as_ref())
                        }
                    };
                    SlotState::Done(val)
                }
                Value::Empty => {
                    self.winning_source_raw.remove(&id);
                    self.font_size_custom_unscaled.remove(&id);
                    if let Some(ref d) = def
                        && d.syntax != PropertySyntax::Universal
                    {
                        iacvt = true;
                        if d.inherits {
                            self.sync_inherited_font_size_unscaled(id, false);
                        }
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
                        }
                    } else {
                        let (val, failed) =
                            self.finalize_raw_value(id, &raw, def.as_ref(), None, None, false);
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
                    }
                } else {
                    let (val, _) =
                        self.finalize_raw_value(id, theme_raw, def.as_ref(), None, None, true);
                    SlotState::Done(val)
                }
            } else {
                self.winning_source_raw.remove(&id);
                if def.as_ref().is_some_and(|d| !d.inherits) {
                    self.font_size_custom_unscaled.remove(&id);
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

    #[allow(clippy::too_many_arguments)]
    fn finish_substituted_custom(
        &mut self,
        id: CustomPropId,
        next_raw: &str,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
        from_theme: bool,
    ) -> Result<(), ResolveError> {
        if let Some(kw) = parse_single_wide_keyword(next_raw) {
            self.deferred_color_scheme.remove(&id);
            self.deferred_font_rel.remove(&id);
            self.deferred_lh_rel.remove(&id);
            match kw {
                CssWideKeyword::Initial => {
                    self.winning_source_raw.remove(&id);
                    self.font_size_custom_unscaled.remove(&id);
                    self.states
                        .insert(id, SlotState::Done(self.initial_for(def)));
                    return Ok(());
                }
                CssWideKeyword::Inherit => {
                    self.winning_source_raw.remove(&id);
                    self.sync_inherited_font_size_unscaled(id, true);
                    self.states
                        .insert(id, SlotState::Done(self.inherit_for(id, def, true)));
                    return Ok(());
                }
                CssWideKeyword::Unset => {
                    self.winning_source_raw.remove(&id);
                    if def.is_some_and(|d| !d.inherits) {
                        self.font_size_custom_unscaled.remove(&id);
                    } else {
                        self.sync_inherited_font_size_unscaled(id, false);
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
                    self.font_size_custom_unscaled.remove(&id);
                    self.states
                        .insert(id, SlotState::Done(self.unset_for(id, def)));
                    return Ok(());
                }
                CssWideKeyword::Revert => {
                    if let Some((origin, _)) = self.winner_layers.get(&id).copied() {
                        if origin == Origin::Base {
                            self.winning_source_raw.remove(&id);
                            self.font_size_custom_unscaled.remove(&id);
                            self.states
                                .insert(id, SlotState::Done(self.unset_for(id, def)));
                        } else {
                            self.seed_one(id, None, true)?;
                        }
                        return Ok(());
                    }
                    self.winning_source_raw.remove(&id);
                    self.font_size_custom_unscaled.remove(&id);
                    self.states
                        .insert(id, SlotState::Done(self.unset_for(id, def)));
                    return Ok(());
                }
            }
        }
        let (val, failed) =
            self.finalize_raw_value(id, next_raw, def, override_calc, override_color, from_theme);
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
            })
        } else if !has_real_var_token(writer.as_str()) {
            // 源码文本偶然包含 `var(`（例如字符串字面量或 `myvar(1)`），但无真实 `var()` 记号。
            Ok(StepOutcome::DoneRaw(writer.into_string()))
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
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); pending_ids.len()];
        for (u, &id) in pending_ids.iter().enumerate() {
            let Some(SlotState::Pending { raw, .. }) = self.states.get(&id) else {
                continue;
            };
            for target_id in extract_top_level_var_targets(raw) {
                if let Some(&v) = index_of.get(&target_id) {
                    adj[u].push(v);
                }
            }
        }
        tarjan_cyclic_nodes(&adj)
            .into_iter()
            .map(|node| pending_ids[node])
            .collect()
    }

    fn mark_pending_iacvt(&mut self, id: CustomPropId, from_theme: bool) {
        let def = self.prop_defs.get(&id).cloned();
        self.font_size_custom_unscaled.remove(&id);
        let fallback = if from_theme {
            self.initial_for(def.as_ref())
        } else if def.is_some() {
            if def.as_ref().is_some_and(|d| d.inherits) {
                self.sync_inherited_font_size_unscaled(id, false);
            }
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
    ) -> (CustomPropValue, bool) {
        let fallback_on_err = |this: &mut Self| -> CustomPropValue {
            this.font_size_custom_unscaled.remove(&id);
            if from_theme {
                this.initial_for(def)
            } else if def.is_some() {
                if def.is_some_and(|d| d.inherits) {
                    this.sync_inherited_font_size_unscaled(id, false);
                }
                this.unset_for(id, def)
            } else {
                CustomPropValue::GuaranteedInvalid
            }
        };
        let expanded = expand_attr_in_text(raw, self.facts);
        let Some(substituted) = expanded else {
            return (fallback_on_err(self), true);
        };
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            if let (Some(calc), Some(color)) = (override_calc, override_color) {
                if d.syntax.contains_length_like() {
                    if !self.line_height_finalized && contains_lh_unit(&substituted) {
                        self.deferred_lh_rel.insert(id);
                    } else if !self.font_size_finalized && contains_font_relative_unit(&substituted)
                    {
                        self.deferred_font_rel.insert(id);
                    }
                }
                return match validate_syntax_value(&d.syntax, &substituted, calc, color) {
                    Some(typed) => {
                        self.update_font_size_unscaled(
                            id,
                            &typed,
                            raw,
                            Some(d),
                            Some(calc),
                            Some(color),
                        );
                        (CustomPropValue::Valid(typed), false)
                    }
                    None => (fallback_on_err(self), true),
                };
            }
            // 先执行语法合法性校验，非法值立即回退（绝不将未校验脏串暴露给下游 `var()`）。
            let Some(preliminary) = self.validate_typed_custom(&d.syntax, &substituted) else {
                return (fallback_on_err(self), true);
            };
            if d.syntax.contains_color_like() && contains_light_dark_fn(&substituted) {
                self.deferred_color_scheme.insert(id);
            }
            if d.syntax.contains_length_like() {
                if !self.line_height_finalized && contains_lh_unit(&substituted) {
                    self.deferred_lh_rel.insert(id);
                } else if !self.font_size_finalized && contains_font_relative_unit(&substituted) {
                    self.deferred_font_rel.insert(id);
                }
            }
            self.update_font_size_unscaled(id, &preliminary, raw, Some(d), None, None);
            return (CustomPropValue::Valid(preliminary), false);
        }
        self.update_font_size_unscaled(id, &substituted, raw, None, override_calc, override_color);
        (CustomPropValue::Valid(substituted), false)
    }

    fn update_font_size_unscaled(
        &mut self,
        id: CustomPropId,
        layout_val: &str,
        fallback_raw: &str,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) {
        if !self.needs_text_scale_track() {
            return;
        }
        let src_raw = self
            .winning_source_raw
            .get(&id)
            .map_or(fallback_raw, |(r, _)| r.as_str())
            .to_owned();
        let fs_sub = substitute_resolved_vars_for_font_size(&src_raw, self, false, 0)
            .ok()
            .flatten()
            .unwrap_or_else(|| fallback_raw.to_owned());
        let fs_expanded = expand_attr_in_text(&fs_sub, self.facts).unwrap_or(fs_sub);
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            if d.syntax.contains_length_like() {
                let mut fs_calc = override_calc
                    .copied()
                    .unwrap_or_else(|| self.default_typed_calc());
                fs_calc.scale_absolute_lengths = true;
                fs_calc.percent_basis_px = None;
                let mut fs_color = override_color
                    .copied()
                    .unwrap_or_else(|| self.default_typed_color(fs_calc));
                fs_color.calc = fs_calc;
                if let Some(fs_typed) =
                    validate_syntax_value(&d.syntax, &fs_expanded, &fs_calc, &fs_color)
                {
                    let unscaled = unscale_px_tokens(&fs_typed, self.env.text_scale.to_f64());
                    if unscaled != layout_val {
                        self.font_size_custom_unscaled.insert(id, unscaled);
                        return;
                    }
                }
            }
            self.font_size_custom_unscaled.remove(&id);
            return;
        }
        if fs_expanded != layout_val {
            self.font_size_custom_unscaled.insert(id, fs_expanded);
        } else {
            self.font_size_custom_unscaled.remove(&id);
        }
    }

    fn sync_inherited_font_size_unscaled(&mut self, id: CustomPropId, explicit_inherit: bool) {
        let from_parent = explicit_inherit
            .then(|| {
                self.parent_style
                    .and_then(|p| p.font_size_custom_unscaled.as_ref())
                    .and_then(|m| m.get(&id))
                    .cloned()
            })
            .flatten()
            .or_else(|| {
                self.inherited
                    .font_size_custom_unscaled
                    .as_ref()
                    .and_then(|m| m.get(&id))
                    .cloned()
            });
        if let Some(val) = from_parent {
            self.font_size_custom_unscaled.insert(id, val);
        } else {
            self.font_size_custom_unscaled.remove(&id);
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
                    return match self.validate_typed_initial(&d.syntax, init) {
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

    fn default_typed_calc(&self) -> CalcContext {
        let root_fs = self.env.scaled_root_font_size().to_f64_px();
        CalcContext {
            root_font_size_px: root_fs,
            elem_font_size_px: root_fs,
            root_line_height_px: self
                .inherited
                .root_line_height_px
                .map_or(root_fs * 1.2, FixedPx::to_f64_px),
            elem_line_height_px: computed_line_height_px(
                self.inherited.line_height,
                self.inherited.font_size.to_f64_px(),
            ),
            viewport_width_px: self.env.viewport_width.to_f64_px(),
            viewport_height_px: self.env.viewport_height.to_f64_px(),
            text_scale: self.env.text_scale.to_f64(),
            scale_absolute_lengths: false,
            percent_basis_px: None,
        }
    }

    fn default_typed_color(&self, calc: CalcContext) -> ColorEvalCtx {
        ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(self.inherited.color),
            system_colors: self.env.system_colors,
            used_color_scheme: super::resolve_reset::compute_used_color_scheme(
                self.inherited.color_scheme.as_deref(),
                self.env.color_scheme,
            ),
            calc,
        }
    }

    fn validate_typed_custom(&self, syntax: &PropertySyntax, raw: &str) -> Option<String> {
        let calc = self.default_typed_calc();
        let color_ctx = self.default_typed_color(calc);
        validate_syntax_value(syntax, raw, &calc, &color_ctx)
    }

    /// `@property` `initial-value` 始终按初始配色方案（`ColorSchemePref::Light`）求值 `light-dark(...)`。
    fn validate_typed_initial(&self, syntax: &PropertySyntax, raw: &str) -> Option<String> {
        let calc = self.default_typed_calc();
        let color_ctx = ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(self.inherited.color),
            system_colors: self.env.system_colors,
            used_color_scheme: ColorSchemePref::Light,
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

    /// 检测 `raw` 沿当前活跃 `var()` 边是否直接或间接依赖指定延迟集合中的任一已注册属性。
    pub(crate) fn references_deferred_for(&self, raw: &str, include_font_rel: bool) -> bool {
        let has_targets = !self.deferred_lh_rel.is_empty()
            || (include_font_rel && !self.deferred_font_rel.is_empty());
        if !has_targets || !has_real_var_token(raw) {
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
            if self.deferred_lh_rel.contains(&id)
                || (include_font_rel && self.deferred_font_rel.contains(&id))
            {
                return true;
            }
            if let Some((src, _)) = self.winning_source_raw.get(&id) {
                queue.extend(extract_active_referenced_custom_ids(src, &is_valid));
            }
        }
        false
    }

    /// 检测 `font-size` 或 `line-height` 是否沿活跃 `var()` 边直接或间接引用了尚未定稿的字体/行高相对注册属性；
    /// 若构成循环，计算精确的 `forward ∩ backward` 环成员集合并将全部环上属性（含中间未注册属性）按规范失效。
    pub(crate) fn detect_and_break_deferred_cycle(
        &mut self,
        prop_raw: &str,
        include_font_rel: bool,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<bool, ResolveError> {
        let has_targets = !self.deferred_lh_rel.is_empty()
            || (include_font_rel && !self.deferred_font_rel.is_empty());
        if !has_targets || !has_real_var_token(prop_raw) {
            return Ok(false);
        }
        let is_valid =
            |name: &str| matches!(self.lookup_custom_state(name), CustomLookup::Valid(_));
        let mut visited: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut fwd_edges: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        let mut queue: Vec<CustomPropId> =
            extract_active_referenced_custom_ids(prop_raw, &is_valid);
        let mut hit_targets = BTreeSet::new();
        while let Some(id) = queue.pop() {
            if !visited.insert(id) {
                continue;
            }
            if self.deferred_lh_rel.contains(&id)
                || (include_font_rel && self.deferred_font_rel.contains(&id))
            {
                hit_targets.insert(id);
            }
            if let Some((raw, _)) = self.winning_source_raw.get(&id) {
                let nexts = extract_active_referenced_custom_ids(raw, &is_valid);
                queue.extend(nexts.iter().copied());
                fwd_edges.insert(id, nexts);
            }
        }
        if hit_targets.is_empty() {
            return Ok(false);
        }
        // 在前向可达子图上反向 BFS，精确得到位于 `prop ->* u ->* hit_targets` 环上的全部自定义属性。
        let mut rev_edges: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        for (u, vs) in &fwd_edges {
            for &v in vs {
                rev_edges.entry(v).or_default().push(*u);
            }
        }
        let mut cycle_members: BTreeSet<CustomPropId> = hit_targets.clone();
        let mut back_queue: VecDeque<CustomPropId> = hit_targets.iter().copied().collect();
        while let Some(cur) = back_queue.pop_front() {
            if let Some(preds) = rev_edges.get(&cur) {
                for &p in preds {
                    if cycle_members.insert(p) {
                        back_queue.push_back(p);
                    }
                }
            }
        }
        for &id in &cycle_members {
            self.deferred_font_rel.remove(&id);
            self.deferred_lh_rel.remove(&id);
            self.font_size_custom_unscaled.remove(&id);
            if let Some(entry) = self.winners.get_mut(&id) {
                entry.2 = true;
            }
            let def = self.prop_defs.get(&id).cloned();
            let fb = if let Some(ref d) = def {
                if d.inherits {
                    self.sync_inherited_font_size_unscaled(id, false);
                }
                self.unset_for(id, Some(d))
            } else {
                CustomPropValue::GuaranteedInvalid
            };
            self.states.insert(id, SlotState::Done(fb));
        }
        self.re_reduce_dirty_set(&cycle_members, calc, color_ctx, false)?;
        Ok(true)
    }

    /// Pass 5b 后按元素最终 `font-size` 绝对化 `em`/`ex`/`ch`/`cap`/`ic` 注册属性（供后续 `line-height` 使用）。
    pub(crate) fn finalize_font_rel_typed(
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

    /// Pass 5c：按元素最终 `font-size` 与 `line-height` 绝对化含 `lh` 的注册属性并重算全部下游链。
    pub(crate) fn finalize_lh_typed(
        &mut self,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<(), ResolveError> {
        self.line_height_finalized = true;
        let roots = std::mem::take(&mut self.deferred_lh_rel);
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
        // 单遍扫描构建反向依赖邻接表并以 BFS 收集传递脏集（O(V + E)）。
        let mut rev_deps: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        for (&id, (raw, _)) in &self.winning_source_raw {
            if !include_roots && roots.contains(&id) {
                continue;
            }
            for target in extract_referenced_custom_ids(raw) {
                rev_deps.entry(target).or_default().push(id);
            }
        }
        let mut dirty: BTreeSet<CustomPropId> = if include_roots {
            roots.clone()
        } else {
            BTreeSet::new()
        };
        let mut bfs: VecDeque<CustomPropId> = roots.iter().copied().collect();
        let mut seen_bfs: BTreeSet<CustomPropId> = roots.clone();
        while let Some(cur) = bfs.pop_front() {
            if let Some(deps) = rev_deps.get(&cur) {
                for &dep in deps {
                    if seen_bfs.insert(dep) {
                        dirty.insert(dep);
                        bfs.push_back(dep);
                    }
                }
            }
        }
        if dirty.is_empty() {
            return Ok(());
        }

        // 先对无 `var()` 的脏根直接以最新上下文求值，含 `var()` 的脏节点全部从原始 `winning_source_raw` 重新进入 Pending。
        for &id in &dirty {
            self.missing_theme_causes.remove(&id);
            self.font_size_custom_unscaled.remove(&id);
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
                );
                if failed && let Some(entry) = self.winners.get_mut(&id) {
                    entry.2 = true;
                }
                self.states.insert(id, SlotState::Done(val));
            }
        }
        self.run_reduction_fixpoint(Some(calc), Some(color_ctx))
    }

    pub(crate) fn lookup_font_size_unscaled(&self, name: &str) -> Option<&str> {
        let Ok(PropertyId::Custom(id)) = PropertyId::try_from_css_name(name) else {
            return None;
        };
        self.font_size_custom_unscaled.get(&id).map(String::as_str)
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
        if !self.font_size_custom_unscaled.is_empty() {
            style.font_size_custom_unscaled =
                Some(Arc::new(self.font_size_custom_unscaled.clone()));
        }
    }
}

enum StepOutcome {
    StillWaiting,
    DoneRaw(String),
    Reduced { next_raw: String, next_steps: usize },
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
