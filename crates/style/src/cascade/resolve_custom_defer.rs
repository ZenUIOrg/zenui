//! 自定义属性延迟求值（`color-scheme`/`font-size`/`line-height`）、间接循环消解、脏集重算与主题回退展开。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use zenui_css::lexer::{CssToken, tokenize, trim_css_ascii_ws};
use zenui_css::value::{CssWideKeyword, validate_declaration_value_str};

use super::calc_eval::CalcContext;
use super::color_eval::ColorEvalCtx;
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, RegisteredProps};
use super::facts::ResolveError;
use super::property::{CustomPropId, StandardProperty};
use super::property_syntax::{
    contains_font_relative_unit, contains_lh_unit, contains_light_dark_fn, contains_rlh_unit,
    contains_root_font_relative_unit, validate_syntax_value,
};
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, PropertyTrace};
use super::resolve_attr::{
    AttrKind, AttrPrepareOutcome, eval_attr_number_value, eval_attr_unit_value,
    extract_active_pending_targets, finish_attr_type_syntax, parse_allowed_attr_syntax,
    parse_attr_header, prepare_attr_type_syntax_input, trim_end_css_ws,
};
use super::resolve_custom::{
    CustomLookup, CustomResolver, SlotState, WinningSource, is_typed_registration,
};
use super::resolve_theme::{
    DEFER_COLOR_SCHEME, DEFER_FONT_REL, DEFER_LH_REL, ThemeResolved, ThemeSlot, ThemeStepOutcome,
    lookup_theme_slot_for_attr, reduce_theme_slot_once,
};
use super::resolve_var::{
    TokenSafeWriter, extract_active_referenced_custom_ids, extract_referenced_custom_ids,
    find_matching_paren, has_real_var_or_attr_token, parse_single_wide_keyword, split_var_args,
    substitute_resolved_vars_for_font_size, tarjan_cyclic_nodes,
    try_escape_css_string_literal_bounded, unscale_px_tokens,
};
use super::sheet::{PropertySyntax, RegisteredProperty};

impl<'a> CustomResolver<'a> {
    pub(super) fn resolve_theme_initial_entry(&self, def: &RegisteredProperty) -> ThemeResolved {
        match def.initial_value.as_ref() {
            Some(init) if def.syntax != PropertySyntax::Universal => {
                match self.validate_typed_initial(&def.syntax, init) {
                    Some(norm) => ThemeResolved::Valid {
                        value: norm,
                        deferred_raw: None,
                        deferred_flags: 0,
                        font_size_unscaled: None,
                        attr_tainted: false,
                    },
                    None => ThemeResolved::Invalid,
                }
            }
            Some(init) => ThemeResolved::Valid {
                value: init.clone(),
                deferred_raw: None,
                deferred_flags: 0,
                font_size_unscaled: None,
                attr_tainted: false,
            },
            None => ThemeResolved::Invalid,
        }
    }

    fn compute_theme_font_size_unscaled(
        &self,
        layout_val: &str,
        fs_raw: Option<String>,
        def: Option<&RegisteredProperty>,
    ) -> Option<String> {
        let fs_expanded = fs_raw?;
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            let mut fs_calc = self.default_typed_calc();
            fs_calc.scale_absolute_lengths = true;
            fs_calc.percent_basis_px = None;
            let mut fs_color = self.default_typed_color(fs_calc);
            fs_color.calc = fs_calc;
            let fs_typed = validate_syntax_value(&d.syntax, &fs_expanded, &fs_calc, &fs_color)?;
            let unscaled = unscale_px_tokens(&fs_typed, self.env.text_scale.to_f64());
            return (unscaled != layout_val).then_some(unscaled);
        }
        (fs_expanded != layout_val).then_some(fs_expanded)
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_theme_slot_value(
        &self,
        id: CustomPropId,
        raw: String,
        deferred_raw: Option<String>,
        fs_raw: Option<String>,
        dep_flags: u8,
        attr_tainted: bool,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> ThemeResolved {
        let def = self.prop_defs.get(&id);
        if parse_single_wide_keyword(&raw).is_some() {
            return def.map_or(ThemeResolved::Invalid, |d| {
                self.resolve_theme_initial_entry(d)
            });
        }
        let expanded = raw;
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            let mut self_flags = 0u8;
            if contains_light_dark_fn(&expanded) {
                self_flags |= DEFER_COLOR_SCHEME;
            }
            if contains_font_relative_unit(&expanded)
                || (self.facts.is_root() && contains_root_font_relative_unit(&expanded))
            {
                self_flags |= DEFER_FONT_REL;
            }
            if contains_lh_unit(&expanded) || (self.facts.is_root() && contains_rlh_unit(&expanded))
            {
                self_flags |= DEFER_LH_REL;
            }
            let validated = match (override_calc, override_color) {
                (Some(calc), Some(color)) => {
                    validate_syntax_value(&d.syntax, &expanded, calc, color)
                }
                _ => self.validate_typed_custom(&d.syntax, &expanded),
            };
            return match validated {
                Some(norm) => {
                    let font_size_unscaled =
                        self.compute_theme_font_size_unscaled(&norm, fs_raw, Some(d));
                    let total_flags = dep_flags | self_flags;
                    let next_deferred_raw = if total_flags == 0 {
                        None
                    } else if self_flags != 0 && dep_flags == 0 {
                        Some(expanded)
                    } else {
                        deferred_raw.or(Some(expanded))
                    };
                    ThemeResolved::Valid {
                        value: norm,
                        deferred_raw: next_deferred_raw,
                        deferred_flags: total_flags,
                        font_size_unscaled,
                        attr_tainted,
                    }
                }
                None => self.resolve_theme_initial_entry(d),
            };
        }
        let font_size_unscaled = self.compute_theme_font_size_unscaled(&expanded, fs_raw, None);
        ThemeResolved::Valid {
            value: expanded,
            deferred_raw: if dep_flags == 0 { None } else { deferred_raw },
            deferred_flags: dep_flags,
            font_size_unscaled,
            attr_tainted,
        }
    }

    fn finalize_theme_failure(&self, id: CustomPropId, failed: ThemeResolved) -> ThemeResolved {
        if let ThemeResolved::MissingTheme(_) = failed
            && self.env.strict_theme_tokens
        {
            return failed;
        }
        if let Some(d) = self.prop_defs.get(&id)
            && d.syntax != PropertySyntax::Universal
        {
            self.resolve_theme_initial_entry(d)
        } else {
            failed
        }
    }

    fn ensure_theme_resolved(&mut self) -> Result<(), ResolveError> {
        if self.resolved_theme.is_some() {
            return Ok(());
        }
        self.resolved_theme = Some(self.compute_resolved_theme(None, None)?);
        Ok(())
    }

    /// 一次性按 O(V + E) 拓扑就绪队列 + Tarjan SCC 求值纯主题层（仅读 `env.theme_vars` 与 `prop_defs`，
    /// 绝不混入元素局部声明或非根祖先的 `inherited.custom_props`），并强制受控于单元素自定义属性总字节预算。
    fn compute_resolved_theme(
        &self,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<BTreeMap<CustomPropId, ThemeResolved>, ResolveError> {
        let mut slots: BTreeMap<CustomPropId, ThemeSlot> = BTreeMap::new();
        let mut total_theme_bytes = 0usize;
        let insert_theme_slot = |slots: &mut BTreeMap<CustomPropId, ThemeSlot>,
                                 total_bytes: &mut usize,
                                 id: CustomPropId,
                                 slot: ThemeSlot|
         -> Result<(), ResolveError> {
            let new_bytes = slot.byte_len();
            let old_bytes = slots.get(&id).map_or(0, ThemeSlot::byte_len);
            let updated = total_bytes
                .saturating_sub(old_bytes)
                .saturating_add(new_bytes);
            if updated > super::resolve::MAX_ELEMENT_CUSTOM_PROP_BYTES {
                return Err(ResolveError::EvalDepthExceeded {
                    property: id.as_str().to_owned(),
                });
            }
            *total_bytes = updated;
            slots.insert(id, slot);
            Ok(())
        };
        let mut pending_set: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut theme_revert_depth: BTreeMap<CustomPropId, usize> = BTreeMap::new();

        let track_fs = self.needs_text_scale_track();
        for (id, raw) in self.env.theme_vars.iter() {
            if self.theme_cycle_broken.contains(&id) {
                let done = self.finalize_theme_failure(id, ThemeResolved::Invalid);
                insert_theme_slot(
                    &mut slots,
                    &mut total_theme_bytes,
                    id,
                    ThemeSlot::Done(done),
                )?;
                continue;
            }
            let Some(pre) = self.unwind_theme_attr_and_revert(id, raw, &mut theme_revert_depth)
            else {
                let done = self.finalize_theme_failure(id, ThemeResolved::Invalid);
                insert_theme_slot(
                    &mut slots,
                    &mut total_theme_bytes,
                    id,
                    ThemeSlot::Done(done),
                )?;
                continue;
            };
            if !has_real_var_or_attr_token(&pre) {
                let fs_raw = track_fs.then(|| pre.clone());
                let done = self.finalize_theme_slot_value(
                    id,
                    pre,
                    None,
                    fs_raw,
                    0,
                    false,
                    override_calc,
                    override_color,
                );
                insert_theme_slot(
                    &mut slots,
                    &mut total_theme_bytes,
                    id,
                    ThemeSlot::Done(done),
                )?;
            } else {
                pending_set.insert(id);
                let fs_raw = track_fs.then(|| pre.clone());
                insert_theme_slot(
                    &mut slots,
                    &mut total_theme_bytes,
                    id,
                    ThemeSlot::Pending {
                        raw: pre,
                        deferred_raw: None,
                        fs_raw,
                        deferred_flags: 0,
                        steps: 0,
                        attr_tainted: false,
                    },
                )?;
            }
        }

        let mut waiters: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        let mut remaining_wait: BTreeMap<CustomPropId, usize> = BTreeMap::new();
        let mut ready: VecDeque<CustomPropId> = VecDeque::new();
        let mut in_queue: BTreeSet<CustomPropId> = BTreeSet::new();

        let enqueue_or_wait =
            |id: CustomPropId,
             slots: &BTreeMap<CustomPropId, ThemeSlot>,
             pending_set: &BTreeSet<CustomPropId>,
             waiters: &mut BTreeMap<CustomPropId, Vec<CustomPropId>>,
             remaining_wait: &mut BTreeMap<CustomPropId, usize>,
             ready: &mut VecDeque<CustomPropId>,
             in_queue: &mut BTreeSet<CustomPropId>| {
                let Some(ThemeSlot::Pending { raw, .. }) = slots.get(&id) else {
                    return;
                };
                let lookup_fn =
                    |n: &str| lookup_theme_slot_for_attr(n, slots, self.prop_defs, self);
                let mut targets = extract_active_pending_targets(raw, self.facts, &lookup_fn);
                targets.sort_unstable();
                targets.dedup();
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
            };

        let wake_completed = |id: CustomPropId,
                              pending_set: &mut BTreeSet<CustomPropId>,
                              waiters: &mut BTreeMap<CustomPropId, Vec<CustomPropId>>,
                              remaining_wait: &mut BTreeMap<CustomPropId, usize>,
                              ready: &mut VecDeque<CustomPropId>,
                              in_queue: &mut BTreeSet<CustomPropId>| {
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
        };

        let initial_pending: Vec<CustomPropId> = pending_set.iter().copied().collect();
        for id in initial_pending {
            enqueue_or_wait(
                id,
                &slots,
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
                let Some((raw, deferred_raw, fs_raw, deferred_flags, steps, attr_tainted)) =
                    slots.get(&id).and_then(|s| match s {
                        ThemeSlot::Pending {
                            raw,
                            deferred_raw,
                            fs_raw,
                            deferred_flags,
                            steps,
                            attr_tainted,
                        } => Some((
                            raw.clone(),
                            deferred_raw.clone(),
                            fs_raw.clone(),
                            *deferred_flags,
                            *steps,
                            *attr_tainted,
                        )),
                        ThemeSlot::Done(_) => None,
                    })
                else {
                    pending_set.remove(&id);
                    continue;
                };
                match reduce_theme_slot_once(
                    &raw,
                    deferred_raw.as_deref(),
                    fs_raw.as_deref(),
                    deferred_flags,
                    steps,
                    attr_tainted,
                    &slots,
                    self.prop_defs,
                    self,
                ) {
                    ThemeStepOutcome::Next(next_pending @ ThemeSlot::Pending { .. }) => {
                        insert_theme_slot(&mut slots, &mut total_theme_bytes, id, next_pending)?;
                        enqueue_or_wait(
                            id,
                            &slots,
                            &pending_set,
                            &mut waiters,
                            &mut remaining_wait,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    ThemeStepOutcome::Next(ThemeSlot::Done(ThemeResolved::Valid {
                        value: next_raw,
                        deferred_raw: next_def_raw,
                        deferred_flags: next_dep_flags,
                        font_size_unscaled: next_fs_raw,
                        attr_tainted: next_tainted,
                    })) => {
                        if parse_single_wide_keyword(&next_raw) == Some(CssWideKeyword::RevertLayer)
                        {
                            let depth = theme_revert_depth.get(&id).copied().unwrap_or(0);
                            if let Some(next_fb) =
                                self.env.theme_vars.revert_layer_fallback(id, depth)
                            {
                                theme_revert_depth.insert(id, depth + 1);
                                let Some(next_fb) = self.unwind_theme_attr_and_revert(
                                    id,
                                    next_fb,
                                    &mut theme_revert_depth,
                                ) else {
                                    let done =
                                        self.finalize_theme_failure(id, ThemeResolved::Invalid);
                                    insert_theme_slot(
                                        &mut slots,
                                        &mut total_theme_bytes,
                                        id,
                                        ThemeSlot::Done(done),
                                    )?;
                                    wake_completed(
                                        id,
                                        &mut pending_set,
                                        &mut waiters,
                                        &mut remaining_wait,
                                        &mut ready,
                                        &mut in_queue,
                                    );
                                    continue;
                                };
                                if has_real_var_or_attr_token(&next_fb) {
                                    let fs_raw = track_fs.then(|| next_fb.clone());
                                    insert_theme_slot(
                                        &mut slots,
                                        &mut total_theme_bytes,
                                        id,
                                        ThemeSlot::Pending {
                                            raw: next_fb,
                                            deferred_raw: None,
                                            fs_raw,
                                            deferred_flags: 0,
                                            steps: 0,
                                            attr_tainted: false,
                                        },
                                    )?;
                                    enqueue_or_wait(
                                        id,
                                        &slots,
                                        &pending_set,
                                        &mut waiters,
                                        &mut remaining_wait,
                                        &mut ready,
                                        &mut in_queue,
                                    );
                                    continue;
                                }
                                let fs_raw = track_fs.then(|| next_fb.clone());
                                let done = self.finalize_theme_slot_value(
                                    id,
                                    next_fb,
                                    None,
                                    fs_raw,
                                    0,
                                    false,
                                    override_calc,
                                    override_color,
                                );
                                insert_theme_slot(
                                    &mut slots,
                                    &mut total_theme_bytes,
                                    id,
                                    ThemeSlot::Done(done),
                                )?;
                                wake_completed(
                                    id,
                                    &mut pending_set,
                                    &mut waiters,
                                    &mut remaining_wait,
                                    &mut ready,
                                    &mut in_queue,
                                );
                                continue;
                            }
                        }
                        let done = self.finalize_theme_slot_value(
                            id,
                            next_raw,
                            next_def_raw,
                            next_fs_raw,
                            next_dep_flags,
                            next_tainted,
                            override_calc,
                            override_color,
                        );
                        insert_theme_slot(
                            &mut slots,
                            &mut total_theme_bytes,
                            id,
                            ThemeSlot::Done(done),
                        )?;
                        wake_completed(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut remaining_wait,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    ThemeStepOutcome::Next(ThemeSlot::Done(failed)) => {
                        let done = self.finalize_theme_failure(id, failed);
                        insert_theme_slot(
                            &mut slots,
                            &mut total_theme_bytes,
                            id,
                            ThemeSlot::Done(done),
                        )?;
                        wake_completed(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut remaining_wait,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    ThemeStepOutcome::NoChange(blocking_deps) => {
                        let mut pending_deps = 0usize;
                        for target_id in blocking_deps {
                            if pending_set.contains(&target_id) {
                                waiters.entry(target_id).or_default().push(id);
                                pending_deps += 1;
                            }
                        }
                        if pending_deps == 0 {
                            // 进度守卫：纯主题归约若无进展且无任何活跃 Pending 依赖，立即收敛失效并唤醒下游。
                            let done = self.finalize_theme_failure(id, ThemeResolved::Invalid);
                            insert_theme_slot(
                                &mut slots,
                                &mut total_theme_bytes,
                                id,
                                ThemeSlot::Done(done),
                            )?;
                            wake_completed(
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
                }
            }

            if pending_set.is_empty() {
                break;
            }
            let rem_pending: Vec<CustomPropId> = pending_set.iter().copied().collect();
            let idx_of: BTreeMap<CustomPropId, usize> = rem_pending
                .iter()
                .enumerate()
                .map(|(i, &id)| (id, i))
                .collect();
            let mut adj: Vec<Vec<usize>> = vec![Vec::new(); rem_pending.len()];
            for (u, &id) in rem_pending.iter().enumerate() {
                let Some(ThemeSlot::Pending { raw, .. }) = slots.get(&id) else {
                    continue;
                };
                let lookup_fn =
                    |n: &str| lookup_theme_slot_for_attr(n, &slots, self.prop_defs, self);
                for target in extract_active_pending_targets(raw, self.facts, &lookup_fn) {
                    if let Some(&v) = idx_of.get(&target) {
                        adj[u].push(v);
                    }
                }
            }
            let cyclic = tarjan_cyclic_nodes(&adj);
            if cyclic.is_empty() {
                for id in rem_pending {
                    let done = self.finalize_theme_failure(id, ThemeResolved::Invalid);
                    insert_theme_slot(
                        &mut slots,
                        &mut total_theme_bytes,
                        id,
                        ThemeSlot::Done(done),
                    )?;
                    pending_set.remove(&id);
                }
                break;
            }
            for node_idx in cyclic {
                let cid = rem_pending[node_idx];
                let done = self.finalize_theme_failure(cid, ThemeResolved::Invalid);
                insert_theme_slot(
                    &mut slots,
                    &mut total_theme_bytes,
                    cid,
                    ThemeSlot::Done(done),
                )?;
                wake_completed(
                    cid,
                    &mut pending_set,
                    &mut waiters,
                    &mut remaining_wait,
                    &mut ready,
                    &mut in_queue,
                );
            }
        }

        Ok(slots
            .into_iter()
            .filter_map(|(id, slot)| match slot {
                ThemeSlot::Done(entry) => Some((id, entry)),
                ThemeSlot::Pending { .. } => None,
            })
            .collect())
    }

    fn refresh_resolved_theme_if_needed(
        &mut self,
        roots: &BTreeSet<CustomPropId>,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<(), ResolveError> {
        if self.resolved_theme.is_some()
            && roots.iter().any(|id| {
                self.winning_source_raw
                    .get(id)
                    .is_some_and(|s| s.from_theme)
            })
        {
            self.resolved_theme = Some(self.compute_resolved_theme(Some(calc), Some(color_ctx))?);
        }
        Ok(())
    }

    /// 统一从纯主题层表读取 `ThemeVars` 条目并完成延迟队列（`light-dark()` / `em` / `lh` / 根 `rlh`）
    /// 与双轨未缩放缓存登记；常规无 `attr()` 的未注册条目直接 O(1) 返回，零重复词法扫描。
    pub(super) fn resolve_theme_var_fallback(
        &mut self,
        root_id: CustomPropId,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<CustomPropValue, ResolveError> {
        self.clear_deferred(root_id);
        self.ensure_theme_resolved()?;
        let entry = self
            .resolved_theme
            .as_ref()
            .and_then(|m| m.get(&root_id))
            .cloned();
        Ok(match entry {
            Some(ThemeResolved::Valid {
                value,
                deferred_raw,
                deferred_flags,
                font_size_unscaled,
                attr_tainted,
            }) => {
                self.missing_theme_causes.remove(&root_id);
                self.cycle_broken.remove(&root_id);
                self.set_attr_tainted(root_id, attr_tainted);
                if let Some(u) = font_size_unscaled {
                    self.font_size_custom_unscaled.insert(root_id, u);
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                }
                if deferred_flags == 0 {
                    return Ok(CustomPropValue::Valid(value));
                }
                let deferred_raw = deferred_raw.unwrap_or_else(|| value.clone());
                if has_real_var_or_attr_token(&deferred_raw) {
                    if (deferred_flags & DEFER_COLOR_SCHEME) != 0 {
                        self.deferred_color_scheme.insert(root_id);
                    }
                    if (deferred_flags & DEFER_LH_REL) != 0 && !self.line_height_finalized {
                        self.deferred_lh_rel.insert(root_id);
                    } else if (deferred_flags & DEFER_FONT_REL) != 0 && !self.font_size_finalized {
                        self.deferred_font_rel.insert(root_id);
                    }
                    self.winning_source_raw.insert(
                        root_id,
                        WinningSource {
                            raw: deferred_raw,
                            from_theme: true,
                            base_attr_tainted: attr_tainted,
                        },
                    );
                    return Ok(CustomPropValue::Valid(value));
                }
                let (val, failed) = self.finalize_raw_value(
                    root_id,
                    &deferred_raw,
                    def,
                    override_calc,
                    override_color,
                    true,
                    attr_tainted,
                )?;
                if !failed
                    && (self.deferred_color_scheme.contains(&root_id)
                        || self.deferred_font_rel.contains(&root_id)
                        || self.deferred_lh_rel.contains(&root_id))
                {
                    self.winning_source_raw.insert(
                        root_id,
                        WinningSource {
                            raw: deferred_raw,
                            from_theme: true,
                            base_attr_tainted: attr_tainted,
                        },
                    );
                }
                val
            }
            Some(ThemeResolved::MissingTheme(missing)) => {
                self.missing_theme_causes.insert(root_id, missing);
                if is_typed_registration(def) {
                    self.resolve_initial_value(root_id, def)
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                    self.attr_tainted.remove(&root_id);
                    CustomPropValue::GuaranteedInvalid
                }
            }
            Some(ThemeResolved::Invalid) | None => {
                self.missing_theme_causes.remove(&root_id);
                if is_typed_registration(def) {
                    self.resolve_initial_value(root_id, def)
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                    self.attr_tainted.remove(&root_id);
                    CustomPropValue::GuaranteedInvalid
                }
            }
        })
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
        self.refresh_resolved_theme_if_needed(&roots, calc, color_ctx)?;
        self.re_reduce_dirty_set(&roots, calc, color_ctx, true)
    }

    /// 对 `font` 简写源文本展开所有非延迟外层 `var()` 后再按顶层 `/` 切分目标分量片段，
    /// 避免 `font: var(--f)`（`--f: 30px/var(--em) sans-serif`）误判 `font-size` 循环，
    /// 同时收集包围真实循环 `var()` 的外层自定义属性（如 `--f`）以便成环时原子失效。
    pub(crate) fn font_shorthand_cycle_slice_and_wrappers(
        &self,
        raw: &str,
        target_prop: StandardProperty,
    ) -> (String, Vec<CustomPropId>) {
        let include_font_rel = target_prop == StandardProperty::FontSize;
        let mut spans: Vec<(CustomPropId, usize, usize)> = Vec::new();
        let mut active_attrs: Vec<String> = Vec::new();
        let mut remaining_steps = MAX_SUBST_STEPS;
        let expanded = self
            .expand_non_deferred_for_font(
                raw,
                include_font_rel,
                0,
                false,
                &mut active_attrs,
                &mut remaining_steps,
                &mut spans,
            )
            .map_or_else(|| raw.to_owned(), |(s, _)| s);
        let Ok(tokens) = tokenize(&expanded) else {
            return (expanded, Vec::new());
        };
        let mut depth = 0usize;
        let mut slash_pos: Option<(usize, usize)> = None;
        for tok in &tokens {
            match &tok.token {
                CssToken::Function(_) | CssToken::LeftParen | CssToken::LeftBracket => depth += 1,
                CssToken::RightParen | CssToken::RightBracket => depth = depth.saturating_sub(1),
                CssToken::Delim('/') if depth == 0 => {
                    slash_pos = Some((tok.span.offset, tok.span.offset + tok.span.len));
                    break;
                }
                _ => {}
            }
        }
        let (slice_start, slice_end) = match (slash_pos, target_prop) {
            (Some((s, _)), StandardProperty::FontSize) => (0, s),
            (Some((_, e)), StandardProperty::LineHeight) => (e, expanded.len()),
            (None, StandardProperty::FontSize) => (0, expanded.len()),
            (None, _) => return (String::new(), Vec::new()),
            (Some((s, _)), _) => (0, s),
        };
        let slice = expanded[slice_start..slice_end].to_owned();
        let mut wrappers: Vec<CustomPropId> = spans
            .into_iter()
            .filter_map(|(cid, a, b)| (a < slice_end && b > slice_start).then_some(cid))
            .collect();
        wrappers.sort_unstable();
        wrappers.dedup();
        (slice, wrappers)
    }

    #[allow(clippy::too_many_arguments)]
    fn expand_non_deferred_for_font(
        &self,
        raw: &str,
        include_font_rel: bool,
        depth: usize,
        from_theme_ctx: bool,
        active_attrs: &mut Vec<String>,
        remaining_steps: &mut usize,
        spans: &mut Vec<(CustomPropId, usize, usize)>,
    ) -> Option<(String, bool)> {
        if depth > MAX_VAR_DEPTH || *remaining_steps == 0 {
            return None;
        }
        let tokens = tokenize(raw).ok()?;
        let mut writer = TokenSafeWriter::with_capacity(raw.len());
        let mut prev_end = tokens.first().map_or(0, |t| t.span.offset);
        let mut hit_deferred = false;
        let mut i = 0;
        while i < tokens.len() {
            let tok = &tokens[i];
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("var")
                && let Some(close_idx) = find_matching_paren(&tokens, i)
            {
                if *remaining_steps == 0 {
                    return None;
                }
                *remaining_steps -= 1;
                let inner = &tokens[i + 1..close_idx];
                if let Some((var_name, fb)) = split_var_args(raw, inner) {
                    let cid = CustomPropId::lookup_existing(&var_name);
                    let is_direct_deferred = cid.is_some_and(|id| {
                        self.deferred_lh_rel.contains(&id)
                            || (include_font_rel && self.deferred_font_rel.contains(&id))
                    });
                    if is_direct_deferred {
                        hit_deferred = true;
                        let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
                        prev_end = end_off;
                        i = close_idx + 1;
                        continue;
                    }
                    let lookup = if from_theme_ctx && !self.facts.is_root() {
                        self.lookup_isolated_theme_state(&var_name)
                    } else {
                        self.lookup_custom_state(&var_name)
                    };
                    let start_off = writer.len();
                    match lookup {
                        CustomLookup::Valid { value: val, .. } => {
                            let src_info = cid.and_then(|id| {
                                self.winning_source_raw.get(&id).and_then(|src| {
                                    (!from_theme_ctx || self.facts.is_root() || src.from_theme)
                                        .then_some((id, src.raw.as_str(), src.from_theme))
                                })
                            });
                            if let Some((id, src, next_ft)) = src_info
                                && has_real_var_or_attr_token(src)
                            {
                                let mut nested_spans = Vec::new();
                                let (sub, nested_hit_deferred) = self
                                    .expand_non_deferred_for_font(
                                        src,
                                        include_font_rel,
                                        depth + 1,
                                        next_ft,
                                        active_attrs,
                                        remaining_steps,
                                        &mut nested_spans,
                                    )?;
                                writer.push_substituted(&sub);
                                if nested_hit_deferred {
                                    hit_deferred = true;
                                    let end_off = writer.len();
                                    let shift = end_off.saturating_sub(sub.len());
                                    spans.push((id, start_off, end_off));
                                    for (nid, a, b) in nested_spans {
                                        spans.push((nid, a + shift, b + shift));
                                    }
                                }
                            } else {
                                writer.push_substituted(&val);
                            }
                        }
                        _ => {
                            let fb_raw = fb?;
                            let mut nested_spans = Vec::new();
                            let (sub, nested_hit_deferred) = self.expand_non_deferred_for_font(
                                fb_raw,
                                include_font_rel,
                                depth + 1,
                                from_theme_ctx,
                                active_attrs,
                                remaining_steps,
                                &mut nested_spans,
                            )?;
                            writer.push_substituted(&sub);
                            if nested_hit_deferred {
                                hit_deferred = true;
                                let shift = writer.len().saturating_sub(sub.len());
                                for (nid, a, b) in nested_spans {
                                    spans.push((nid, a + shift, b + shift));
                                }
                            }
                        }
                    }
                    if writer.len() > MAX_VAR_EXPANDED_BYTES {
                        return None;
                    }
                    prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                    i = close_idx + 1;
                    continue;
                }
            }
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("attr")
                && let Some(close_idx) = find_matching_paren(&tokens, i)
            {
                if *remaining_steps == 0 {
                    return None;
                }
                *remaining_steps -= 1;
                let inner = &tokens[i + 1..close_idx];
                let (attr_name, kind, fb_meta) = parse_attr_header(raw, inner)?;
                let fb_raw = fb_meta.map(|f| f.text);
                if let Some(fb) = fb_raw
                    && validate_declaration_value_str(fb, false, true).is_err()
                {
                    return None;
                }
                let present = self.facts.subject().and_then(|n| n.attr(attr_name));
                let direct_rep = match (kind, present) {
                    (AttrKind::Legacy | AttrKind::RawString, Some(v)) => Some(
                        try_escape_css_string_literal_bounded(v, MAX_VAR_EXPANDED_BYTES)?,
                    ),
                    (AttrKind::Legacy, None) if fb_raw.is_none() => Some("\"\"".to_owned()),
                    (AttrKind::Number, Some(v)) => eval_attr_number_value(v),
                    (AttrKind::Unit(u), Some(v)) => eval_attr_unit_value(v, u),
                    _ => None,
                };
                if let Some(rep) = direct_rep {
                    writer.push_substituted(&rep);
                } else {
                    let mut use_fallback = true;
                    if let AttrKind::TypeSyntax(s) = kind
                        && let Some(parsed_syntax) = parse_allowed_attr_syntax(s)
                        && let Some(v) = present
                        && !active_attrs.iter().any(|a| a == attr_name)
                    {
                        let prepared = match prepare_attr_type_syntax_input(v) {
                            AttrPrepareOutcome::Valid(s) => Some(s),
                            AttrPrepareOutcome::Invalid => None,
                            AttrPrepareOutcome::BudgetExceeded => return None,
                        };
                        if let Some(prepared) = prepared {
                            let mut nested_spans = Vec::new();
                            active_attrs.push(attr_name.to_owned());
                            let expanded_opt = self.expand_non_deferred_for_font(
                                &prepared,
                                include_font_rel,
                                depth + 1,
                                from_theme_ctx,
                                active_attrs,
                                remaining_steps,
                                &mut nested_spans,
                            );
                            active_attrs.pop();
                            if let Some((sub, nested_hit_deferred)) = expanded_opt {
                                let converted = if nested_hit_deferred {
                                    Some(
                                        zenui_css::lexer::normalize_eof_trailing_backslash_escape(
                                            &sub,
                                        )
                                        .into_owned(),
                                    )
                                } else {
                                    finish_attr_type_syntax(&sub, parsed_syntax.as_ref())
                                };
                                if let Some(converted) = converted {
                                    use_fallback = false;
                                    writer.push_substituted(&converted);
                                    if nested_hit_deferred {
                                        hit_deferred = true;
                                        let shift = writer.len().saturating_sub(converted.len());
                                        for (nid, a, b) in nested_spans {
                                            spans.push((nid, a + shift, b + shift));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if use_fallback {
                        let fb = fb_raw?;
                        if fb.is_empty() {
                            writer.push_substituted("");
                        } else {
                            let mut nested_spans = Vec::new();
                            let (sub, nested_hit_deferred) = self.expand_non_deferred_for_font(
                                fb,
                                include_font_rel,
                                depth + 1,
                                from_theme_ctx,
                                active_attrs,
                                remaining_steps,
                                &mut nested_spans,
                            )?;
                            let trimmed_sub = trim_end_css_ws(&sub);
                            writer.push_substituted(trimmed_sub);
                            if nested_hit_deferred {
                                hit_deferred = true;
                                let shift = writer.len().saturating_sub(trimmed_sub.len());
                                for (nid, a, b) in nested_spans {
                                    spans.push((nid, a + shift, b + shift));
                                }
                            }
                        }
                    }
                }
                if writer.len() > MAX_VAR_EXPANDED_BYTES {
                    return None;
                }
                prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                i = close_idx + 1;
                continue;
            }
            let tok_end = tok.span.offset + tok.span.len;
            writer.push_literal_with_gap(
                &tok.token,
                &raw[prev_end..tok.span.offset],
                &raw[tok.span.offset..tok_end],
            );
            prev_end = tok_end;
            i += 1;
        }
        Some((writer.into_string(), hit_deferred))
    }

    /// 在隔离主题求值路径中校验 `<declaration-value>` 并沿 `revert_layer_fallback` 链逐层回退直接 `revert-layer`。
    fn unwind_theme_attr_and_revert(
        &self,
        id: CustomPropId,
        initial_raw: &str,
        theme_revert_depth: &mut BTreeMap<CustomPropId, usize>,
    ) -> Option<String> {
        let mut cur = initial_raw.to_owned();
        loop {
            if zenui_css::value::validate_declaration_value_str(&cur, false, true).is_err() {
                return None;
            }
            if parse_single_wide_keyword(&cur) == Some(CssWideKeyword::RevertLayer) {
                let depth = theme_revert_depth.get(&id).copied().unwrap_or(0);
                if let Some(next_fb) = self.env.theme_vars.revert_layer_fallback(id, depth) {
                    cur = next_fb.to_owned();
                    theme_revert_depth.insert(id, depth + 1);
                    continue;
                }
            }
            return Some(cur);
        }
    }

    /// 检测 `raw` 沿当前活跃 `var()` / `attr()` 边是否直接或间接依赖指定延迟集合中的任一已注册属性。
    pub(crate) fn references_deferred_for(&self, raw: &str, include_font_rel: bool) -> bool {
        let has_targets = !self.deferred_lh_rel.is_empty()
            || (include_font_rel && !self.deferred_font_rel.is_empty());
        if !has_targets || !has_real_var_or_attr_token(raw) {
            return false;
        }
        let lookup = |name: &str| self.lookup_custom_state(name);
        let mut visited: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut queue: Vec<CustomPropId> =
            extract_active_referenced_custom_ids(raw, self.facts, &lookup);
        while let Some(id) = queue.pop() {
            if !visited.insert(id) {
                continue;
            }
            if self.deferred_lh_rel.contains(&id)
                || (include_font_rel && self.deferred_font_rel.contains(&id))
            {
                return true;
            }
            if let Some(src) = self.winning_source_raw.get(&id) {
                let nexts = extract_active_referenced_custom_ids(&src.raw, self.facts, &|name| {
                    if src.from_theme && !self.facts.is_root() {
                        self.lookup_isolated_theme_state(name)
                    } else {
                        self.lookup_custom_state(name)
                    }
                });
                for target in nexts {
                    if src.from_theme
                        && !self.facts.is_root()
                        && !self
                            .winning_source_raw
                            .get(&target)
                            .is_some_and(|s| s.from_theme)
                    {
                        continue;
                    }
                    queue.push(target);
                }
            }
        }
        false
    }

    /// 检测 `font-size` 或 `line-height` 是否沿活跃 `var()` 边直接或间接引用了尚未定稿的字体/行高相对注册属性；
    /// 若构成循环，计算精确的 `forward ∩ backward` 环成员集合并将全部环上属性永久标记循环失效。
    pub(crate) fn detect_and_break_deferred_cycle(
        &mut self,
        prop_raw: &str,
        extra_cycle_wrappers: &[CustomPropId],
        include_font_rel: bool,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<bool, ResolveError> {
        let has_targets = !self.deferred_lh_rel.is_empty()
            || (include_font_rel && !self.deferred_font_rel.is_empty());
        if !has_targets || !has_real_var_or_attr_token(prop_raw) {
            return Ok(false);
        }
        let lookup = |name: &str| self.lookup_custom_state(name);
        let mut visited: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut fwd_edges: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        let mut queue: Vec<CustomPropId> =
            extract_active_referenced_custom_ids(prop_raw, self.facts, &lookup);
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
            if let Some(src) = self.winning_source_raw.get(&id) {
                let nexts: Vec<CustomPropId> =
                    extract_active_referenced_custom_ids(&src.raw, self.facts, &|name| {
                        if src.from_theme && !self.facts.is_root() {
                            self.lookup_isolated_theme_state(name)
                        } else {
                            self.lookup_custom_state(name)
                        }
                    })
                    .into_iter()
                    .filter(|target| {
                        !(src.from_theme && !self.facts.is_root())
                            || self
                                .winning_source_raw
                                .get(target)
                                .is_some_and(|s| s.from_theme)
                    })
                    .collect();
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
        cycle_members.extend(extra_cycle_wrappers.iter().copied());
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
            let from_theme = self
                .winning_source_raw
                .get(&id)
                .is_some_and(|s| s.from_theme);
            self.cycle_broken.insert(id);
            if from_theme {
                self.theme_cycle_broken.insert(id);
            }
            self.winning_source_raw.remove(&id);
            self.deferred_color_scheme.remove(&id);
            self.deferred_font_rel.remove(&id);
            self.deferred_lh_rel.remove(&id);
            if let Some(entry) = self.winners.get_mut(&id) {
                entry.2 = true;
            }
            let def = self.prop_defs.get(&id).cloned();
            let fb = if !is_typed_registration(def.as_ref()) {
                self.font_size_custom_unscaled.remove(&id);
                self.attr_tainted.remove(&id);
                CustomPropValue::GuaranteedInvalid
            } else if from_theme {
                self.resolve_initial_value(id, def.as_ref())
            } else {
                self.resolve_unset_value(id, def.as_ref(), Some(calc), Some(color_ctx))?
            };
            self.insert_state(id, SlotState::Done(fb))?;
        }
        self.re_reduce_dirty_set(&cycle_members, calc, color_ctx, false)?;
        Ok(true)
    }

    /// Pass 5b 后按元素最终 `font-size` 绝对化 `em`/`ex`/`ch`/`cap`/`ic`（及 `:root` 下 `rem`/`rex`/`rch`/`rcap`/`ric`）
    /// 注册属性（供后续 `line-height` 使用）。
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
        self.refresh_resolved_theme_if_needed(&roots, calc, color_ctx)?;
        self.re_reduce_dirty_set(&roots, calc, color_ctx, true)
    }

    /// Pass 5c：按元素最终 `font-size` 与 `line-height` 绝对化含 `lh` / 根 `rlh` 的注册属性并重算全部下游链。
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
        self.refresh_resolved_theme_if_needed(&roots, calc, color_ctx)?;
        self.re_reduce_dirty_set(&roots, calc, color_ctx, true)
    }

    /// 按原始 `winning_source_raw` 从头重算脏集合（`roots` 及其全部未循环失效的传递依赖者），
    /// 彻底消除多跳 `@property` 链上的过期中间值快照问题，同时永不复活已破环属性。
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
        // 单遍扫描构建反向依赖邻接表并以 BFS 收集传递脏集（O(V + E)）；永久跳过 `cycle_broken`。
        let mut rev_deps: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        for (&id, src) in &self.winning_source_raw {
            if self.cycle_broken.contains(&id) || (!include_roots && roots.contains(&id)) {
                continue;
            }
            for target in extract_referenced_custom_ids(&src.raw, self.facts) {
                if src.from_theme
                    && !self.facts.is_root()
                    && !self
                        .winning_source_raw
                        .get(&target)
                        .is_some_and(|s| s.from_theme)
                {
                    continue;
                }
                rev_deps.entry(target).or_default().push(id);
            }
        }
        let mut dirty: BTreeSet<CustomPropId> = if include_roots {
            roots
                .iter()
                .copied()
                .filter(|id| !self.cycle_broken.contains(id))
                .collect()
        } else {
            BTreeSet::new()
        };
        let mut bfs: VecDeque<CustomPropId> = roots.iter().copied().collect();
        let mut seen_bfs: BTreeSet<CustomPropId> = roots.clone();
        while let Some(cur) = bfs.pop_front() {
            if let Some(deps) = rev_deps.get(&cur) {
                for &dep in deps {
                    if !self.cycle_broken.contains(&dep) && seen_bfs.insert(dep) {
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
            self.attr_tainted.remove(&id);
            self.clear_deferred(id);
            if let Some(entry) = self.winners.get_mut(&id) {
                entry.2 = false;
            }
            let Some(src) = self.winning_source_raw.get(&id).cloned() else {
                continue;
            };
            let def = self.prop_defs.get(&id).cloned();
            if has_real_var_or_attr_token(&src.raw) {
                self.insert_state(
                    id,
                    SlotState::Pending {
                        raw: src.raw,
                        def,
                        steps: 0,
                        from_theme: src.from_theme,
                        attr_tainted: src.base_attr_tainted,
                    },
                )?;
            } else {
                self.finish_substituted_custom(
                    id,
                    &src.raw,
                    def.as_ref(),
                    Some(calc),
                    Some(color_ctx),
                    src.from_theme,
                    src.base_attr_tainted,
                )?;
            }
        }
        self.run_reduction_fixpoint(Some(calc), Some(color_ctx))
    }

    pub(super) fn update_font_size_unscaled(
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
            .map_or(fallback_raw, |s| s.raw.as_str())
            .to_owned();
        let fs_expanded =
            substitute_resolved_vars_for_font_size(&src_raw, self, self.facts, false, 0)
                .ok()
                .flatten()
                .map(|sub| sub.text)
                .unwrap_or_else(|| fallback_raw.to_owned());
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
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
            self.font_size_custom_unscaled.remove(&id);
            return;
        }
        if fs_expanded != layout_val {
            self.font_size_custom_unscaled.insert(id, fs_expanded);
        } else {
            self.font_size_custom_unscaled.remove(&id);
        }
    }

    pub(super) fn sync_inherited_font_size_unscaled(
        &mut self,
        id: CustomPropId,
        explicit_inherit: bool,
    ) {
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

    pub(crate) fn commit_into_style(
        &self,
        style: &mut ComputedStyle,
        traces: &mut BTreeMap<String, PropertyTrace>,
        record_trace: bool,
    ) {
        let mut reg_map = BTreeMap::new();
        let mut inherited_reg_map = BTreeMap::new();
        let mut custom_map = BTreeMap::new();
        let mut tainted_set = BTreeSet::new();
        for (&id, state) in &self.states {
            let SlotState::Done(val) = state else {
                continue;
            };
            if matches!(val, CustomPropValue::Valid(_)) && self.attr_tainted.contains(&id) {
                tainted_set.insert(id);
            }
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
                        value: trim_css_ascii_ws(val.as_valid().unwrap_or("")).to_owned(),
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
        if !tainted_set.is_empty() {
            style.attr_tainted_custom = Some(Arc::new(tainted_set));
        }
    }
}
