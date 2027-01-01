//! 自定义属性（`--*`）求值、确定性活跃依赖图 + Tarjan SCC 循环检测、`var()`/`attr()` 代换与 `direction` 优先求值。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use zenui_css_value_parse::lexer::{CssToken, tokenize};
use zenui_css_value_parse::value::{CssWideKeyword, validate_declaration_value_str};

use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited};
use super::facts::{Environment, Facts, ResolveError, StrictMissing};
use super::property::CustomPropId;
use super::property_syntax::{
    contains_font_relative_unit, contains_lh_unit, contains_light_dark_fn, contains_rlh_unit,
    contains_root_font_relative_unit, validate_syntax_value,
};
use super::resolve::{
    MAX_ELEMENT_CUSTOM_PROP_BYTES, MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES,
    RawCandidate,
};
use super::resolve_attr::{
    CustomAttrOutcome, eval_attr_in_custom_step, extract_active_pending_targets,
};
pub(super) use super::resolve_custom_commit::CustomLookup;
pub(crate) use super::resolve_custom_commit::VarLookup;
use super::resolve_theme::ThemeResolved;
use super::resolve_var::{
    TokenSafeWriter, find_matching_paren, has_real_var_or_attr_token, parse_single_wide_keyword,
    split_var_args, tarjan_cyclic_nodes,
};
pub(crate) use super::resolve_var::{
    escape_css_string_literal, reparse_substituted_value, resolve_direction,
    substitute_resolved_vars_checked, substitute_resolved_vars_for_font_size,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::shorthand::serialize_css_value_raw;
use super::theme_palette::theme_var_slot_from_name;
use super::types::ColorSchemePref;
use super::value::Value;

/// 仅非通用语法（`syntax != "*"`）的 `@property` 才在 IACVT 时回退至 `unset`/`initial-value`；
/// 通用语法（`syntax: "*"`）按 CSS Properties & Values 1 与未注册属性一致，在 IACVT 时成为 guaranteed-invalid。
pub(super) fn is_typed_registration(def: Option<&RegisteredProperty>) -> bool {
    def.is_some_and(|d| d.syntax != PropertySyntax::Universal)
}

#[derive(Clone, Debug)]
pub(super) enum SlotState {
    Pending {
        raw: String,
        def: Option<RegisteredProperty>,
        steps: usize,
        from_theme: bool,
        attr_tainted: bool,
    },
    Done(CustomPropValue),
}

#[derive(Clone, Debug)]
pub(super) struct WinningSource {
    pub(super) raw: String,
    pub(super) from_theme: bool,
    pub(super) base_attr_tainted: bool,
}

pub(crate) struct CustomResolver<'a> {
    pub(super) prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
    pub(super) raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
    pub(super) facts: &'a Facts,
    pub(super) inherited: &'a Inherited,
    pub(super) parent_style: Option<&'a ComputedStyle>,
    pub(super) env: &'a Environment,
    pub(super) sheet_theme_defaults: &'a BTreeMap<CustomPropId, &'a str>,
    pub(super) ephemeral_custom_props: &'a BTreeMap<CustomPropId, &'a str>,
    pub(super) sheet_default_only: BTreeSet<CustomPropId>,
    pub(super) states: BTreeMap<CustomPropId, SlotState>,
    total_state_bytes: usize,
    pub(super) winners: BTreeMap<CustomPropId, (Option<String>, Vec<String>, bool)>,
    pub(super) winner_layers: BTreeMap<CustomPropId, u32>,
    sorted_custom_order: BTreeMap<CustomPropId, Vec<usize>>,
    theme_revert_depth: BTreeMap<CustomPropId, usize>,
    /// 每个参与求值的自定义属性当前的原始胜出源文本与来源/污点元数据（回退为空/关键字/破环时移除）。
    pub(super) winning_source_raw: BTreeMap<CustomPropId, WinningSource>,
    /// 已在 Tarjan SCC 或 Pass 5 延迟循环检测中永久失效的属性集合，后续脏集重算不得复活。
    pub(super) cycle_broken: BTreeSet<CustomPropId>,
    /// 源自纯主题层且已破环的属性集合，刷新 `resolved_theme` 时保持失效不复活。
    pub(super) theme_cycle_broken: BTreeSet<CustomPropId>,
    pub(super) missing_theme_causes: BTreeMap<CustomPropId, String>,
    /// 需要按最终 `color-scheme` 重算的已注册自定义属性 ID 集合（仅存 ID，绝不缓存过期串）。
    pub(super) deferred_color_scheme: BTreeSet<CustomPropId>,
    /// 需要按最终 `font-size` 重算的已注册自定义属性 ID 集合（`em`/`ex`/`ch`/`cap`/`ic`）。
    pub(super) deferred_font_rel: BTreeSet<CustomPropId>,
    /// 需要按最终 `line-height` 重算的已注册自定义属性 ID 集合（含 `lh` 或 `:root` `rlh`）。
    pub(super) deferred_lh_rel: BTreeSet<CustomPropId>,
    /// 当 `text_scale != 1.0` 时，保存需供 `font-size` 使用的预去缩放自定义属性字体轨道串。
    pub(super) font_size_custom_unscaled: BTreeMap<CustomPropId, String>,
    /// 当前元素携带 `attr()` 污点的自定义属性集合（含继承与传递感染）。
    pub(super) attr_tainted: BTreeSet<CustomPropId>,
    pub(super) font_size_finalized: bool,
    pub(super) line_height_finalized: bool,
    pub(super) resolved_theme: Option<BTreeMap<CustomPropId, ThemeResolved>>,
    pub(super) fast_inherited_only: bool,
    pub(super) fast_root_theme_only: bool,
    /// 增量自定义属性基线（源自父级继承表或 `:root` 纯字面量主题表），跳过未覆写条目的逐项克隆。
    pub(super) delta_base: Option<&'a Arc<CustomProps>>,
    /// `delta_base` 是否源自父级 `inherited.custom_props`（`false` 表示源自 `:root` 纯字面量 `env.theme_vars`）。
    pub(super) delta_from_inherited: bool,
    /// 单调递增的状态变更版本号，供 `PendingShorthandCache` 跨 Pass 5 延迟求值/破环自动失效。
    pub(super) revision: u64,
}

impl<'a> CustomResolver<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
        raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
        sheet_theme_defaults: &'a BTreeMap<CustomPropId, &'a str>,
        ephemeral_custom_props: &'a BTreeMap<CustomPropId, &'a str>,
        facts: &'a Facts,
        inherited: &'a Inherited,
        parent_style: Option<&'a ComputedStyle>,
        env: &'a Environment,
    ) -> Self {
        let text_scale_active = {
            let s = env.text_scale.to_f64();
            s.is_finite() && s > 0.0 && (s - 1.0).abs() > 1e-9
        };
        let fast_inherited_only = !facts.is_root()
            && inherited.from_parent
            && raw_custom.is_empty()
            && prop_defs.is_empty()
            && ephemeral_custom_props.is_empty()
            && sheet_theme_defaults.keys().all(|id| {
                inherited
                    .custom_props
                    .as_ref()
                    .is_some_and(|c| c.values.contains_key(id))
            });
        let fast_root_theme_only = facts.is_root()
            && !text_scale_active
            && raw_custom.is_empty()
            && prop_defs.is_empty()
            && ephemeral_custom_props.is_empty()
            && env.theme_vars.is_pure_literal()
            && sheet_theme_defaults
                .keys()
                .all(|id| env.theme_vars.get(*id).is_some());
        let root_overrides_derived_dep = if facts.is_root() {
            let dep_mask = env.theme_vars.derived_dep_mask();
            !dep_mask.is_empty()
                && raw_custom
                    .keys()
                    .chain(prop_defs.keys())
                    .chain(sheet_theme_defaults.keys())
                    .chain(ephemeral_custom_props.keys())
                    .any(|id| {
                        theme_var_slot_from_name(id.as_str()).is_some_and(|s| dep_mask.contains(s))
                    })
        } else {
            false
        };
        let (delta_base, delta_from_inherited) = if fast_inherited_only
            || fast_root_theme_only
            || text_scale_active
        {
            (None, false)
        } else if !facts.is_root() && inherited.from_parent {
            (inherited.custom_props.as_ref(), true)
        } else if facts.is_root() && !root_overrides_derived_dep && env.theme_vars.is_pure_literal()
        {
            (env.theme_vars.root_custom_props(), false)
        } else {
            (None, false)
        };
        let total_state_bytes = if let Some(base) = delta_base {
            base.values.values().fold(0usize, |acc, v| match v {
                CustomPropValue::Valid(s) => acc.saturating_add(s.len()),
                CustomPropValue::GuaranteedInvalid => acc,
            })
        } else {
            0
        };
        let font_size_custom_unscaled = if fast_inherited_only || fast_root_theme_only {
            BTreeMap::new()
        } else {
            inherited
                .font_size_custom_unscaled()
                .map(|m| (**m).clone())
                .unwrap_or_default()
        };
        Self {
            prop_defs,
            raw_custom,
            sheet_theme_defaults,
            ephemeral_custom_props,
            sheet_default_only: BTreeSet::new(),
            facts,
            inherited,
            parent_style,
            env,
            states: BTreeMap::new(),
            total_state_bytes,
            winners: BTreeMap::new(),
            winner_layers: BTreeMap::new(),
            sorted_custom_order: BTreeMap::new(),
            theme_revert_depth: BTreeMap::new(),
            winning_source_raw: BTreeMap::new(),
            cycle_broken: BTreeSet::new(),
            theme_cycle_broken: BTreeSet::new(),
            missing_theme_causes: BTreeMap::new(),
            deferred_color_scheme: BTreeSet::new(),
            deferred_font_rel: BTreeSet::new(),
            deferred_lh_rel: BTreeSet::new(),
            font_size_custom_unscaled,
            attr_tainted: BTreeSet::new(),
            font_size_finalized: false,
            line_height_finalized: false,
            resolved_theme: None,
            fast_inherited_only,
            fast_root_theme_only,
            delta_base,
            delta_from_inherited,
            revision: 0,
        }
    }

    /// 是否存在任何可能与 `font-size` / `line-height` 成环的延迟已注册自定义属性。
    #[inline]
    pub(crate) fn has_deferred_cycle_targets(&self, include_font_rel: bool) -> bool {
        !self.deferred_lh_rel.is_empty() || (include_font_rel && !self.deferred_font_rel.is_empty())
    }

    /// 返回当前自定义属性求值状态的版本号（任何槽位、主题层或污点变更都会递增）。
    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }

    fn slot_byte_len(state: &SlotState) -> usize {
        match state {
            SlotState::Pending { raw, .. } => raw.len(),
            SlotState::Done(CustomPropValue::Valid(s)) => s.len(),
            SlotState::Done(CustomPropValue::GuaranteedInvalid) => 0,
        }
    }

    /// 写入槽位并按单元素累计字节上限检查内存预算，防止大量 64 KB 自定义属性叠加放大内存。
    pub(super) fn insert_state(
        &mut self,
        id: CustomPropId,
        state: SlotState,
    ) -> Result<(), ResolveError> {
        let added = Self::slot_byte_len(&state);
        let removed = match self.states.get(&id) {
            Some(prev) => Self::slot_byte_len(prev),
            None => self
                .delta_base
                .and_then(|c| c.values.get(&id))
                .map_or(0, |v| match v {
                    CustomPropValue::Valid(s) => s.len(),
                    CustomPropValue::GuaranteedInvalid => 0,
                }),
        };
        let next_total = self
            .total_state_bytes
            .saturating_sub(removed)
            .saturating_add(added);
        if next_total > MAX_ELEMENT_CUSTOM_PROP_BYTES {
            return Err(ResolveError::EvalDepthExceeded {
                property: id.as_str().to_owned(),
            });
        }
        self.states.insert(id, state);
        self.total_state_bytes = next_total;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }

    pub(super) fn needs_text_scale_track(&self) -> bool {
        let s = self.env.text_scale.to_f64();
        s.is_finite() && s > 0.0 && (s - 1.0).abs() > 1e-9
    }

    /// 以迭代活跃依赖图归约 + Tarjan 强连通分量检测解析全部自定义属性，
    /// 保证循环失效结果完全不依赖全局 `CustomPropId` 驻留次序且回退不会破坏循环判定。
    pub(crate) fn resolve_all(&mut self) -> Result<(), ResolveError> {
        if self.fast_inherited_only || self.fast_root_theme_only {
            return Ok(());
        }
        let mut all_ids: BTreeSet<CustomPropId> = BTreeSet::new();
        all_ids.extend(self.raw_custom.keys().copied());
        all_ids.extend(self.prop_defs.keys().copied());
        if self.delta_base.is_none()
            && let Some(ref inherited_props) = self.inherited.custom_props
        {
            all_ids.extend(inherited_props.values.keys().copied());
        }
        if self.delta_base.is_none() && (self.facts.is_root() || !self.inherited.from_parent) {
            for (id, _) in self.env.theme_vars.iter() {
                all_ids.insert(id);
            }
        }
        if let Some(base) = self.delta_base {
            for &id in self.sheet_theme_defaults.keys() {
                if !base.values.contains_key(&id) {
                    all_ids.insert(id);
                }
            }
        } else {
            all_ids.extend(self.sheet_theme_defaults.keys().copied());
        }
        all_ids.extend(self.ephemeral_custom_props.keys().copied());

        // 1. 种子初始化：完成各自定义属性级联胜出选择、CSS-wide 关键字及不含 `var()` 的直接值。
        for id in all_ids {
            self.seed_one(id, None, None, None)?;
        }

        // 2. 固定点迭代：DAG 归约 + Tarjan SCC 循环消除。
        self.run_reduction_fixpoint(None, None)
    }

    pub(super) fn run_reduction_fixpoint(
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

        // 严格拓扑栅栏调度：每个 Pending 节点等待其全部顶层活跃 Pending 依赖完成后再入队，
        // 保证宽扇入 DAG 每次归约同时消解全部顶层 `var()`，绝不按驻留顺序多计 `steps`。
        let mut waiters: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        let mut remaining_wait: BTreeMap<CustomPropId, usize> = BTreeMap::new();
        let mut ready: VecDeque<CustomPropId> = VecDeque::new();
        let mut in_queue: BTreeSet<CustomPropId> = BTreeSet::new();

        let initial_pending: Vec<CustomPropId> = pending_set.iter().copied().collect();
        for id in initial_pending {
            self.enqueue_or_wait_pending(
                id,
                &pending_set,
                &mut waiters,
                &mut remaining_wait,
                &mut ready,
                &mut in_queue,
            );
        }

        while !pending_set.is_empty() {
            while let Some(id) = ready.pop_front() {
                in_queue.remove(&id);
                remaining_wait.remove(&id);
                let Some(SlotState::Pending {
                    raw,
                    def,
                    steps,
                    from_theme,
                    attr_tainted,
                }) = self.states.get(&id).cloned()
                else {
                    pending_set.remove(&id);
                    continue;
                };
                match self.reduce_one_step(id, &raw, steps, from_theme, attr_tainted)? {
                    StepOutcome::StillWaiting(blocking_deps) => {
                        let mut pending_deps = 0usize;
                        for target_id in blocking_deps {
                            if pending_set.contains(&target_id) {
                                waiters.entry(target_id).or_default().push(id);
                                pending_deps += 1;
                            }
                        }
                        if pending_deps == 0 {
                            // 进度守卫：若本步未产生任何进展且已无剩余活跃 Pending 依赖，直接置为 IACVT 并唤醒下游，彻底杜绝自旋。
                            self.missing_theme_causes.remove(&id);
                            self.mark_pending_iacvt(id, from_theme, override_calc, override_color)?;
                            self.wake_completed_pending(
                                id,
                                &mut pending_set,
                                &mut waiters,
                                &mut remaining_wait,
                                &mut ready,
                                &mut in_queue,
                            );
                        } else {
                            remaining_wait.insert(id, pending_deps);
                        }
                    }
                    StepOutcome::DoneRaw {
                        raw: final_raw,
                        attr_tainted: final_tainted,
                    } => {
                        self.finish_substituted_custom(
                            id,
                            &final_raw,
                            def.as_ref(),
                            override_calc,
                            override_color,
                            from_theme,
                            final_tainted,
                        )?;
                        self.after_pending_step(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut remaining_wait,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    StepOutcome::Reduced {
                        next_raw,
                        next_steps,
                        attr_tainted: next_tainted,
                    } => {
                        if has_real_var_or_attr_token(&next_raw) {
                            self.insert_state(
                                id,
                                SlotState::Pending {
                                    raw: next_raw,
                                    def,
                                    steps: next_steps,
                                    from_theme,
                                    attr_tainted: next_tainted,
                                },
                            )?;
                            self.enqueue_or_wait_pending(
                                id,
                                &pending_set,
                                &mut waiters,
                                &mut remaining_wait,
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
                                next_tainted,
                            )?;
                            self.after_pending_step(
                                id,
                                &mut pending_set,
                                &mut waiters,
                                &mut remaining_wait,
                                &mut ready,
                                &mut in_queue,
                            );
                        }
                    }
                    StepOutcome::MissingTheme(missing_name) => {
                        self.missing_theme_causes.insert(id, missing_name);
                        self.mark_pending_iacvt(id, from_theme, override_calc, override_color)?;
                        self.wake_completed_pending(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut remaining_wait,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    StepOutcome::Invalid => {
                        self.missing_theme_causes.remove(&id);
                        self.mark_pending_iacvt(id, from_theme, override_calc, override_color)?;
                        self.wake_completed_pending(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut remaining_wait,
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
                    self.mark_pending_iacvt(id, from_theme, override_calc, override_color)?;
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
                self.cycle_broken.insert(id);
                self.winning_source_raw.remove(&id);
                self.clear_deferred(id);
                self.mark_pending_iacvt(id, from_theme, override_calc, override_color)?;
                self.wake_completed_pending(
                    id,
                    &mut pending_set,
                    &mut waiters,
                    &mut remaining_wait,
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
        remaining_wait: &mut BTreeMap<CustomPropId, usize>,
        ready: &mut VecDeque<CustomPropId>,
        in_queue: &mut BTreeSet<CustomPropId>,
    ) {
        let Some(SlotState::Pending {
            raw, from_theme, ..
        }) = self.states.get(&id)
        else {
            return;
        };
        let targets = extract_active_pending_targets(
            raw,
            self.facts,
            &|name| {
                if *from_theme && !self.facts.is_root() {
                    self.lookup_isolated_theme_state(name)
                } else {
                    self.lookup_custom_state(name)
                }
            },
            self.is_full_cascade(),
        );
        let mut pending_deps = 0usize;
        for target_id in targets {
            if pending_set.contains(&target_id) {
                waiters.entry(target_id).or_default().push(id);
                pending_deps += 1;
            }
        }
        if pending_deps == 0 {
            remaining_wait.remove(&id);
            if in_queue.insert(id) {
                ready.push_back(id);
            }
        } else {
            remaining_wait.insert(id, pending_deps);
        }
    }

    fn after_pending_step(
        &self,
        id: CustomPropId,
        pending_set: &mut BTreeSet<CustomPropId>,
        waiters: &mut BTreeMap<CustomPropId, Vec<CustomPropId>>,
        remaining_wait: &mut BTreeMap<CustomPropId, usize>,
        ready: &mut VecDeque<CustomPropId>,
        in_queue: &mut BTreeSet<CustomPropId>,
    ) {
        if matches!(self.states.get(&id), Some(SlotState::Pending { .. })) {
            self.enqueue_or_wait_pending(id, pending_set, waiters, remaining_wait, ready, in_queue);
        } else {
            self.wake_completed_pending(id, pending_set, waiters, remaining_wait, ready, in_queue);
        }
    }

    fn wake_completed_pending(
        &self,
        id: CustomPropId,
        pending_set: &mut BTreeSet<CustomPropId>,
        waiters: &mut BTreeMap<CustomPropId, Vec<CustomPropId>>,
        remaining_wait: &mut BTreeMap<CustomPropId, usize>,
        ready: &mut VecDeque<CustomPropId>,
        in_queue: &mut BTreeSet<CustomPropId>,
    ) {
        pending_set.remove(&id);
        remaining_wait.remove(&id);
        if let Some(dependents) = waiters.remove(&id) {
            for dep in dependents {
                if !pending_set.contains(&dep) {
                    continue;
                }
                let rem = remaining_wait
                    .entry(dep)
                    .and_modify(|c| *c = c.saturating_sub(1))
                    .or_insert(0);
                if *rem == 0 && in_queue.insert(dep) {
                    ready.push_back(dep);
                }
            }
        }
    }

    pub(super) fn set_winner_trace(
        &mut self,
        id: CustomPropId,
        winner: Option<String>,
        iacvt: bool,
    ) {
        let Some(list) = self.raw_custom.get(&id) else {
            return;
        };
        if let Some(entry) = self.winners.get_mut(&id) {
            entry.0 = winner;
            entry.2 = iacvt;
        } else {
            let mut matched: Vec<String> = list.iter().filter_map(|c| c.label.clone()).collect();
            matched.sort();
            matched.dedup();
            self.winners.insert(id, (winner, matched, iacvt));
        }
    }

    fn seed_one(
        &mut self,
        id: CustomPropId,
        max_ll_exclusive: Option<u32>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<(), ResolveError> {
        let def = self.prop_defs.get(&id).cloned();
        let (winner_info, reverted_past_author) = if let Some(list) = self.raw_custom.get(&id) {
            let order = self.sorted_custom_order.entry(id).or_insert_with(|| {
                super::sort_util::sorted_indices_by_cascade_key(list, |c| c.key)
            });
            let mut max_ll = max_ll_exclusive;
            let mut found = None;
            let mut reverted = false;
            while let Some(idx) = order.pop() {
                let cand = &list[idx];
                if max_ll.is_some_and(|lim| cand.logical_layer >= lim) {
                    continue;
                }
                match cand.decl.value {
                    Value::Wide(kw) => match kw.to_css() {
                        CssWideKeyword::RevertLayer => {
                            max_ll = Some(cand.logical_layer);
                        }
                        CssWideKeyword::Revert => {
                            order.clear();
                            reverted = true;
                            break;
                        }
                        _ => {
                            found = Some((cand.label.clone(), cand.logical_layer, cand.decl.value));
                            break;
                        }
                    },
                    _ => {
                        found = Some((cand.label.clone(), cand.logical_layer, cand.decl.value));
                        break;
                    }
                }
            }
            (found, reverted)
        } else {
            (None, false)
        };

        let mut iacvt = false;
        self.missing_theme_causes.remove(&id);
        self.clear_deferred(id);
        let state = if let Some((winner_lbl, winner_ll, winner_val)) = winner_info {
            self.winner_layers.insert(id, winner_ll);
            self.set_winner_trace(id, winner_lbl, false);
            match winner_val {
                Value::Wide(kw) => {
                    self.winning_source_raw.remove(&id);
                    let val = match kw.to_css() {
                        CssWideKeyword::Initial => self.resolve_initial_value(id, def.as_ref()),
                        CssWideKeyword::Inherit => self.resolve_inherit_value(
                            id,
                            def.as_ref(),
                            true,
                            override_calc,
                            override_color,
                        )?,
                        CssWideKeyword::Unset
                        | CssWideKeyword::Revert
                        | CssWideKeyword::RevertLayer => self.resolve_unset_value(
                            id,
                            def.as_ref(),
                            override_calc,
                            override_color,
                        )?,
                    };
                    SlotState::Done(val)
                }
                Value::Empty => {
                    self.winning_source_raw.remove(&id);
                    if let Some(ref d) = def
                        && d.syntax != PropertySyntax::Universal
                    {
                        iacvt = true;
                        SlotState::Done(self.resolve_unset_value(
                            id,
                            Some(d),
                            override_calc,
                            override_color,
                        )?)
                    } else {
                        self.font_size_custom_unscaled.remove(&id);
                        self.attr_tainted.remove(&id);
                        SlotState::Done(CustomPropValue::Valid(String::new()))
                    }
                }
                _ => {
                    let orig_raw = winner_val
                        .author_custom_text()
                        .or_else(|| winner_val.raw_var_text())
                        .unwrap_or_else(|| serialize_css_value_raw(&winner_val.to_css_value()));
                    if validate_declaration_value_str(&orig_raw, false, true).is_err() {
                        self.winning_source_raw.remove(&id);
                        iacvt = true;
                        let val = if !is_typed_registration(def.as_ref()) {
                            self.font_size_custom_unscaled.remove(&id);
                            self.attr_tainted.remove(&id);
                            CustomPropValue::GuaranteedInvalid
                        } else {
                            self.resolve_unset_value(
                                id,
                                def.as_ref(),
                                override_calc,
                                override_color,
                            )?
                        };
                        SlotState::Done(val)
                    } else {
                        self.winning_source_raw.insert(
                            id,
                            WinningSource {
                                raw: orig_raw.clone(),
                                from_theme: false,
                                base_attr_tainted: false,
                            },
                        );
                        if has_real_var_or_attr_token(&orig_raw) {
                            SlotState::Pending {
                                raw: orig_raw,
                                def: def.clone(),
                                steps: 0,
                                from_theme: false,
                                attr_tainted: false,
                            }
                        } else {
                            let _ = self.finish_substituted_custom(
                                id,
                                &orig_raw,
                                def.as_ref(),
                                override_calc,
                                override_color,
                                false,
                                false,
                            )?;
                            return Ok(());
                        }
                    }
                }
            }
        } else if !reverted_past_author
            && let Some(&ephemeral_raw) = self.ephemeral_custom_props.get(&id)
        {
            self.winner_layers.remove(&id);
            self.set_winner_trace(id, None, false);
            if validate_declaration_value_str(ephemeral_raw, false, true).is_err() {
                self.winning_source_raw.remove(&id);
                iacvt = true;
                let val = if !is_typed_registration(def.as_ref()) {
                    self.font_size_custom_unscaled.remove(&id);
                    self.attr_tainted.remove(&id);
                    CustomPropValue::GuaranteedInvalid
                } else {
                    self.resolve_unset_value(id, def.as_ref(), override_calc, override_color)?
                };
                SlotState::Done(val)
            } else {
                self.winning_source_raw.insert(
                    id,
                    WinningSource {
                        raw: ephemeral_raw.to_owned(),
                        from_theme: false,
                        base_attr_tainted: false,
                    },
                );
                if has_real_var_or_attr_token(ephemeral_raw) {
                    SlotState::Pending {
                        raw: ephemeral_raw.to_owned(),
                        def: def.clone(),
                        steps: 0,
                        from_theme: false,
                        attr_tainted: false,
                    }
                } else {
                    let _ = self.finish_substituted_custom(
                        id,
                        ephemeral_raw,
                        def.as_ref(),
                        override_calc,
                        override_color,
                        false,
                        false,
                    )?;
                    return Ok(());
                }
            }
        } else if self.facts.is_root() {
            self.winner_layers.remove(&id);
            self.set_winner_trace(id, None, false);
            // 文档根元素直接拥有 `@layer theme { :root, :host { … } }` 最低层声明；
            // 仅当作者 `revert` 回退越过作者源（或无主题声明）时退回初始值，`revert-layer` 可回落至主题层。
            if !reverted_past_author
                && let Some(theme_raw) = self
                    .env
                    .theme_vars
                    .get(id)
                    .or_else(|| self.sheet_theme_defaults.get(&id).copied())
            {
                if self.env.theme_vars.get(id).is_none() && !has_real_var_or_attr_token(theme_raw) {
                    self.sheet_default_only.insert(id);
                }
                self.seed_theme_raw(
                    id,
                    theme_raw.to_owned(),
                    def.clone(),
                    override_calc,
                    override_color,
                )?;
                return Ok(());
            }
            self.winning_source_raw.remove(&id);
            let val = self.resolve_initial_value(id, def.as_ref());
            if !reverted_past_author
                && matches!(val, CustomPropValue::GuaranteedInvalid)
                && !is_typed_registration(def.as_ref())
                && self.env.theme_vars.is_missing_required(id.as_str())
            {
                self.missing_theme_causes.insert(id, id.as_str().to_owned());
            }
            SlotState::Done(val)
        } else {
            self.winner_layers.remove(&id);
            self.set_winner_trace(id, None, false);
            // 非根无作者声明（含 `revert` / `revert-layer` 落空）与 `unset` 走同一继承/虚拟根主题/初始值路径。
            self.winning_source_raw.remove(&id);
            let val = self.resolve_unset_value(id, def.as_ref(), override_calc, override_color)?;
            SlotState::Done(val)
        };

        if iacvt && let Some(entry) = self.winners.get_mut(&id) {
            entry.2 = true;
        }
        self.insert_state(id, state)
    }

    fn seed_theme_raw(
        &mut self,
        id: CustomPropId,
        mut cur_raw: String,
        def: Option<RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<(), ResolveError> {
        self.missing_theme_causes.remove(&id);
        loop {
            if validate_declaration_value_str(&cur_raw, false, true).is_err() {
                self.winning_source_raw.remove(&id);
                self.set_winner_trace(id, None, true);
                let val = if !is_typed_registration(def.as_ref()) {
                    self.font_size_custom_unscaled.remove(&id);
                    self.attr_tainted.remove(&id);
                    CustomPropValue::GuaranteedInvalid
                } else {
                    self.resolve_initial_value(id, def.as_ref())
                };
                return self.insert_state(id, SlotState::Done(val));
            }
            if let Some(kw) = parse_single_wide_keyword(&cur_raw) {
                if kw == CssWideKeyword::RevertLayer {
                    let depth = self.theme_revert_depth.get(&id).copied().unwrap_or(0);
                    if let Some(next_fb) = self.env.theme_vars.revert_layer_fallback(id, depth) {
                        cur_raw = next_fb.to_owned();
                        self.theme_revert_depth.insert(id, depth + 1);
                        continue;
                    }
                }
                self.winning_source_raw.remove(&id);
                self.set_winner_trace(id, None, false);
                let val = self.resolve_initial_value(id, def.as_ref());
                return self.insert_state(id, SlotState::Done(val));
            }
            self.winning_source_raw.insert(
                id,
                WinningSource {
                    raw: cur_raw.clone(),
                    from_theme: true,
                    base_attr_tainted: false,
                },
            );
            let state = if has_real_var_or_attr_token(&cur_raw) {
                SlotState::Pending {
                    raw: cur_raw,
                    def,
                    steps: 0,
                    from_theme: true,
                    attr_tainted: false,
                }
            } else {
                let (val, failed) = self.finalize_raw_value(
                    id,
                    &cur_raw,
                    def.as_ref(),
                    override_calc,
                    override_color,
                    true,
                    false,
                )?;
                if failed {
                    self.set_winner_trace(id, None, true);
                }
                SlotState::Done(val)
            };
            return self.insert_state(id, state);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_substituted_custom(
        &mut self,
        id: CustomPropId,
        next_raw: &str,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
        from_theme: bool,
        attr_tainted: bool,
    ) -> Result<bool, ResolveError> {
        if let Some(kw) = parse_single_wide_keyword(next_raw) {
            self.missing_theme_causes.remove(&id);
            self.clear_deferred(id);
            match kw {
                CssWideKeyword::Initial => {
                    self.winning_source_raw.remove(&id);
                    let val = self.resolve_initial_value(id, def);
                    self.insert_state(id, SlotState::Done(val))?;
                    return Ok(false);
                }
                CssWideKeyword::Inherit => {
                    self.winning_source_raw.remove(&id);
                    let val =
                        self.resolve_inherit_value(id, def, true, override_calc, override_color)?;
                    self.insert_state(id, SlotState::Done(val))?;
                    return Ok(false);
                }
                CssWideKeyword::Unset => {
                    self.winning_source_raw.remove(&id);
                    let val = self.resolve_unset_value(id, def, override_calc, override_color)?;
                    self.insert_state(id, SlotState::Done(val))?;
                    return Ok(false);
                }
                CssWideKeyword::RevertLayer => {
                    if !from_theme && let Some(win_ll) = self.winner_layers.get(&id).copied() {
                        self.seed_one(id, Some(win_ll), override_calc, override_color)?;
                        return Ok(false);
                    }
                    if from_theme {
                        let depth = self.theme_revert_depth.get(&id).copied().unwrap_or(0);
                        if let Some(next_fb) = self.env.theme_vars.revert_layer_fallback(id, depth)
                        {
                            let next_fb = next_fb.to_owned();
                            self.theme_revert_depth.insert(id, depth + 1);
                            self.winner_layers.remove(&id);
                            self.set_winner_trace(id, None, false);
                            self.seed_theme_raw(
                                id,
                                next_fb,
                                def.cloned(),
                                override_calc,
                                override_color,
                            )?;
                            return Ok(false);
                        }
                    }
                    self.winner_layers.remove(&id);
                    self.set_winner_trace(id, None, false);
                    self.winning_source_raw.remove(&id);
                    let val = self.resolve_unset_value(id, def, override_calc, override_color)?;
                    self.insert_state(id, SlotState::Done(val))?;
                    return Ok(false);
                }
                CssWideKeyword::Revert => {
                    // 四档 Origin 均属 Author 原点：revert 撤销全部 Author 声明，清除胜者归因。
                    self.winner_layers.remove(&id);
                    self.set_winner_trace(id, None, false);
                    self.winning_source_raw.remove(&id);
                    let val = if self.facts.is_root() {
                        self.resolve_initial_value(id, def)
                    } else {
                        self.resolve_unset_value(id, def, override_calc, override_color)?
                    };
                    self.insert_state(id, SlotState::Done(val))?;
                    return Ok(false);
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
            attr_tainted,
        )?;
        if failed && let Some(entry) = self.winners.get_mut(&id) {
            entry.2 = true;
        }
        self.insert_state(id, SlotState::Done(val))?;
        Ok(failed)
    }

    fn reduce_one_step(
        &self,
        owner: CustomPropId,
        raw: &str,
        steps: usize,
        from_theme: bool,
        mut attr_tainted: bool,
    ) -> Result<StepOutcome, ResolveError> {
        let Ok(tokens) = tokenize(raw) else {
            return Ok(StepOutcome::Invalid);
        };
        let lookup_fn = |name: &str| {
            if from_theme && !self.facts.is_root() {
                self.lookup_isolated_theme_state(name)
            } else {
                self.lookup_custom_state(name)
            }
        };
        let mut writer = TokenSafeWriter::with_capacity(raw.len());
        let mut changed = false;
        let mut max_steps = steps;
        let mut blocking_deps: Vec<CustomPropId> = Vec::new();
        let mut remaining_steps = MAX_SUBST_STEPS;
        let mut prev_end = tokens.first().map_or(0, |t| t.span.offset);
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
                let target_lookup = lookup_fn(&var_name);
                match target_lookup {
                    CustomLookup::Pending => {
                        if let Some(cid) = CustomPropId::lookup_existing(&var_name)
                            && !blocking_deps.contains(&cid)
                        {
                            blocking_deps.push(cid);
                        }
                        let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
                        prev_end = end_off;
                        i = close_idx + 1;
                        continue;
                    }
                    CustomLookup::Valid {
                        value: rep,
                        attr_tainted: dep_tainted,
                    } => {
                        let next_step = steps.saturating_add(1);
                        if next_step > MAX_VAR_DEPTH {
                            return Err(ResolveError::EvalDepthExceeded {
                                property: owner.as_str().to_owned(),
                            });
                        }
                        max_steps = max_steps.max(next_step);
                        attr_tainted |= dep_tainted;
                        writer.push_substituted(&rep);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return Err(ResolveError::EvalDepthExceeded {
                                property: owner.as_str().to_owned(),
                            });
                        }
                        changed = true;
                        prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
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
                            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                            i = close_idx + 1;
                            continue;
                        }
                        if let CustomLookup::Missing(missing_name) = target_lookup {
                            if from_theme {
                                return Ok(StepOutcome::MissingTheme(missing_name));
                            }
                            if self.env.is_strict_missing_var(&missing_name) {
                                return Err(ResolveError::MissingThemeToken { name: missing_name });
                            }
                        }
                        return Ok(StepOutcome::Invalid);
                    }
                }
            }
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("attr")
            {
                let Some(close_idx) = find_matching_paren(&tokens, i) else {
                    return Ok(StepOutcome::Invalid);
                };
                let inner = &tokens[i + 1..close_idx];
                let outcome = eval_attr_in_custom_step(
                    raw,
                    inner,
                    self.facts,
                    &lookup_fn,
                    StrictMissing::from_env(self.env),
                    from_theme,
                    self.is_full_cascade(),
                    steps,
                    &mut remaining_steps,
                )?;
                let (rep, attr_adds_taint) = match outcome {
                    CustomAttrOutcome::Pending(deps) => {
                        for cid in deps {
                            if !blocking_deps.contains(&cid) {
                                blocking_deps.push(cid);
                            }
                        }
                        let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
                        prev_end = end_off;
                        i = close_idx + 1;
                        continue;
                    }
                    CustomAttrOutcome::MissingTheme(m) => {
                        return Ok(StepOutcome::MissingTheme(m));
                    }
                    CustomAttrOutcome::Invalid => return Ok(StepOutcome::Invalid),
                    CustomAttrOutcome::Resolved {
                        value,
                        attr_tainted: adds_taint,
                    } => (value, adds_taint),
                };
                let next_step = steps.saturating_add(1);
                if next_step > MAX_VAR_DEPTH {
                    return Err(ResolveError::EvalDepthExceeded {
                        property: owner.as_str().to_owned(),
                    });
                }
                max_steps = max_steps.max(next_step);
                attr_tainted |= attr_adds_taint;
                writer.push_substituted(&rep);
                if writer.len() > MAX_VAR_EXPANDED_BYTES {
                    return Err(ResolveError::EvalDepthExceeded {
                        property: owner.as_str().to_owned(),
                    });
                }
                changed = true;
                prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                i = close_idx + 1;
                continue;
            }
            let gap = &raw[prev_end..tok.span.offset];
            let tok_end = tok.span.offset + tok.span.len;
            writer.push_literal_with_gap(&tok.token, gap, &raw[tok.span.offset..tok_end]);
            prev_end = tok_end;
            i += 1;
        }

        if changed {
            Ok(StepOutcome::Reduced {
                next_raw: writer.into_string(),
                next_steps: max_steps,
                attr_tainted,
            })
        } else if !has_real_var_or_attr_token(writer.as_str()) {
            // 源码文本偶然包含 `var(` 或 `attr(`，但无真实替换函数记号。
            Ok(StepOutcome::DoneRaw {
                raw: writer.into_string(),
                attr_tainted,
            })
        } else {
            Ok(StepOutcome::StillWaiting(blocking_deps))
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
            let Some(SlotState::Pending {
                raw, from_theme, ..
            }) = self.states.get(&id)
            else {
                continue;
            };
            let targets = extract_active_pending_targets(
                raw,
                self.facts,
                &|name| {
                    if *from_theme && !self.facts.is_root() {
                        self.lookup_isolated_theme_state(name)
                    } else {
                        self.lookup_custom_state(name)
                    }
                },
                self.is_full_cascade(),
            );
            for target_id in targets {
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

    pub(super) fn clear_deferred(&mut self, id: CustomPropId) {
        self.deferred_color_scheme.remove(&id);
        self.deferred_font_rel.remove(&id);
        self.deferred_lh_rel.remove(&id);
    }

    pub(super) fn mark_pending_iacvt(
        &mut self,
        id: CustomPropId,
        from_theme: bool,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<(), ResolveError> {
        self.clear_deferred(id);
        let def = self.prop_defs.get(&id).cloned();
        let fallback = if !is_typed_registration(def.as_ref()) {
            self.font_size_custom_unscaled.remove(&id);
            self.attr_tainted.remove(&id);
            CustomPropValue::GuaranteedInvalid
        } else if from_theme {
            self.resolve_initial_value(id, def.as_ref())
        } else {
            self.resolve_unset_value(id, def.as_ref(), override_calc, override_color)?
        };
        if let Some(entry) = self.winners.get_mut(&id) {
            entry.2 = true;
        }
        self.insert_state(id, SlotState::Done(fallback))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finalize_raw_value(
        &mut self,
        id: CustomPropId,
        raw: &str,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
        from_theme: bool,
        attr_tainted: bool,
    ) -> Result<(CustomPropValue, bool), ResolveError> {
        let fallback_on_err = |this: &mut Self| -> Result<CustomPropValue, ResolveError> {
            if !is_typed_registration(def) {
                this.font_size_custom_unscaled.remove(&id);
                this.attr_tainted.remove(&id);
                Ok(CustomPropValue::GuaranteedInvalid)
            } else if from_theme {
                Ok(this.resolve_initial_value(id, def))
            } else {
                this.resolve_unset_value(id, def, override_calc, override_color)
            }
        };
        let substituted = raw;
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            let needs_lh = contains_lh_unit(substituted)
                || (self.facts.is_root() && contains_rlh_unit(substituted));
            let needs_font_rel = contains_font_relative_unit(substituted)
                || (self.facts.is_root() && contains_root_font_relative_unit(substituted));
            if let (Some(calc), Some(color)) = (override_calc, override_color) {
                return match validate_syntax_value(
                    &d.syntax,
                    substituted,
                    calc,
                    color,
                    self.is_full_cascade(),
                ) {
                    Some(typed) => {
                        if !self.line_height_finalized && needs_lh {
                            self.deferred_lh_rel.insert(id);
                        } else if !self.font_size_finalized && needs_font_rel {
                            self.deferred_font_rel.insert(id);
                        }
                        self.set_attr_tainted(id, attr_tainted);
                        self.update_font_size_unscaled(
                            id,
                            &typed,
                            raw,
                            Some(d),
                            Some(calc),
                            Some(color),
                            from_theme,
                        );
                        Ok((CustomPropValue::Valid(typed), false))
                    }
                    None => Ok((fallback_on_err(self)?, true)),
                };
            }
            // 先执行语法合法性校验，非法值立即回退（绝不将未校验脏串暴露给下游 `var()`）。
            let Some(preliminary) = self.validate_typed_custom(&d.syntax, substituted) else {
                return Ok((fallback_on_err(self)?, true));
            };
            if contains_light_dark_fn(substituted) {
                self.deferred_color_scheme.insert(id);
            }
            if !self.line_height_finalized && needs_lh {
                self.deferred_lh_rel.insert(id);
            } else if !self.font_size_finalized && needs_font_rel {
                self.deferred_font_rel.insert(id);
            }
            self.set_attr_tainted(id, attr_tainted);
            self.update_font_size_unscaled(id, &preliminary, raw, Some(d), None, None, from_theme);
            return Ok((CustomPropValue::Valid(preliminary), false));
        }
        self.set_attr_tainted(id, attr_tainted);
        self.update_font_size_unscaled(
            id,
            substituted,
            raw,
            None,
            override_calc,
            override_color,
            from_theme,
        );
        Ok((CustomPropValue::Valid(substituted.to_owned()), false))
    }

    pub(super) fn set_attr_tainted(&mut self, id: CustomPropId, tainted: bool) {
        let changed = if tainted {
            self.attr_tainted.insert(id)
        } else {
            self.attr_tainted.remove(&id)
        };
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn lookup_custom_state(&self, name: &str) -> CustomLookup {
        let Some(cid) = CustomPropId::lookup_existing(name) else {
            return CustomLookup::Missing(name.to_owned());
        };
        if let Some(missing) = self.missing_theme_causes.get(&cid)
            && self.env.is_strict_missing_var(missing)
        {
            return CustomLookup::Missing(missing.clone());
        }
        match self.states.get(&cid) {
            Some(SlotState::Pending { .. }) => CustomLookup::Pending,
            Some(SlotState::Done(CustomPropValue::Valid(s))) => CustomLookup::Valid {
                value: s.clone(),
                attr_tainted: self.attr_tainted.contains(&cid),
            },
            Some(SlotState::Done(CustomPropValue::GuaranteedInvalid)) => {
                CustomLookup::GuaranteedInvalid
            }
            None => {
                if let Some(base) = self.delta_base {
                    if self.delta_from_inherited
                        && let Some(missing) = self
                            .inherited
                            .missing_theme_causes()
                            .and_then(|m| m.get(&cid))
                        && self.env.is_strict_missing_var(missing)
                    {
                        return CustomLookup::Missing(missing.clone());
                    }
                    match base.values.get(&cid) {
                        Some(CustomPropValue::Valid(s)) => CustomLookup::Valid {
                            value: s.clone(),
                            attr_tainted: self.delta_from_inherited
                                && self
                                    .inherited
                                    .attr_tainted_custom()
                                    .is_some_and(|set| set.contains(&cid)),
                        },
                        Some(CustomPropValue::GuaranteedInvalid) => CustomLookup::GuaranteedInvalid,
                        None => CustomLookup::Missing(name.to_owned()),
                    }
                } else {
                    CustomLookup::Missing(name.to_owned())
                }
            }
        }
    }

    pub(super) fn lookup_isolated_theme_state(&self, name: &str) -> CustomLookup {
        let Some(cid) = CustomPropId::lookup_existing(name) else {
            return CustomLookup::Missing(name.to_owned());
        };
        // 非根虚拟主题别名不得读取本元素作者覆盖：若目标在本元素被作者覆写（`from_theme == false`），
        // 直接取纯主题层已归约快照；否则走常规状态表以读取延迟更新后的主题根值。
        let locally_overridden = self
            .winning_source_raw
            .get(&cid)
            .is_some_and(|s| !s.from_theme)
            || self.winners.contains_key(&cid);
        if locally_overridden
            && let Some(entry) = self.resolved_theme.as_ref().and_then(|m| m.get(&cid))
        {
            return match entry {
                ThemeResolved::Valid {
                    value,
                    attr_tainted,
                    ..
                } => CustomLookup::Valid {
                    value: value.clone(),
                    attr_tainted: *attr_tainted,
                },
                ThemeResolved::MissingTheme(m) if self.env.is_strict_missing_var(m) => {
                    CustomLookup::Missing(m.clone())
                }
                ThemeResolved::MissingTheme(_) | ThemeResolved::Invalid => {
                    CustomLookup::GuaranteedInvalid
                }
            };
        }
        self.lookup_custom_state(name)
    }

    pub(super) fn resolve_initial_value(
        &mut self,
        id: CustomPropId,
        def: Option<&RegisteredProperty>,
    ) -> CustomPropValue {
        self.font_size_custom_unscaled.remove(&id);
        self.attr_tainted.remove(&id);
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

    fn resolve_inherit_value(
        &mut self,
        id: CustomPropId,
        def: Option<&RegisteredProperty>,
        explicit_inherit: bool,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<CustomPropValue, ResolveError> {
        if self.facts.is_root() {
            return Ok(self.resolve_initial_value(id, def));
        }
        if explicit_inherit && let Some(val) = self.try_inherit_parent_slot(id) {
            return Ok(val);
        }
        if let Some(ref inherited_props) = self.inherited.custom_props
            && let Some(val) = inherited_props.values.get(&id)
        {
            self.sync_inherited_font_size_unscaled(id, false);
            let inherited_tainted = self
                .inherited
                .attr_tainted_custom()
                .is_some_and(|set| set.contains(&id));
            self.set_attr_tainted(id, inherited_tainted);
            if let Some(cause) = self
                .inherited
                .missing_theme_causes()
                .and_then(|m| m.get(&id))
            {
                self.missing_theme_causes.insert(id, cause.clone());
            } else {
                self.missing_theme_causes.remove(&id);
            }
            return Ok(val.clone());
        }
        if let Some(val) = self.try_resolve_virtual_theme_inherit(
            id,
            def,
            explicit_inherit,
            override_calc,
            override_color,
        )? {
            return Ok(val);
        }
        let val = self.resolve_initial_value(id, def);
        if matches!(val, CustomPropValue::GuaranteedInvalid)
            && !is_typed_registration(def)
            && self.env.theme_vars.is_missing_required(id.as_str())
        {
            self.missing_theme_causes.insert(id, id.as_str().to_owned());
        }
        Ok(val)
    }

    pub(super) fn resolve_unset_value(
        &mut self,
        id: CustomPropId,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<CustomPropValue, ResolveError> {
        if let Some(d) = def
            && !d.inherits
        {
            return Ok(self.resolve_initial_value(id, Some(d)));
        }
        self.resolve_inherit_value(id, def, false, override_calc, override_color)
    }

    pub(crate) fn is_full_cascade(&self) -> bool {
        matches!(
            self.env.capability.profile(),
            super::capability::CapabilityProfile::FullCascade
        )
    }

    pub(super) fn validate_typed_custom(
        &self,
        syntax: &PropertySyntax,
        raw: &str,
    ) -> Option<String> {
        let calc = self.default_typed_calc();
        let color_ctx = self.default_typed_color(calc);
        validate_syntax_value(syntax, raw, &calc, &color_ctx, self.is_full_cascade())
    }

    /// `@property` `initial-value` 始终按初始配色方案（`ColorSchemePref::Light`）求值 `light-dark(...)` 与系统色。
    pub(super) fn validate_typed_initial(
        &self,
        syntax: &PropertySyntax,
        raw: &str,
    ) -> Option<String> {
        let calc = self.default_typed_calc();
        let color_ctx = ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(self.inherited.color),
            system_colors: super::resolve_reset::effective_system_colors(
                self.env,
                ColorSchemePref::Light,
            ),
            used_color_scheme: ColorSchemePref::Light,
            calc,
        };
        validate_syntax_value(syntax, raw, &calc, &color_ctx, self.is_full_cascade())
    }
}

enum StepOutcome {
    StillWaiting(Vec<CustomPropId>),
    DoneRaw {
        raw: String,
        attr_tainted: bool,
    },
    Reduced {
        next_raw: String,
        next_steps: usize,
        attr_tainted: bool,
    },
    MissingTheme(String),
    Invalid,
}
