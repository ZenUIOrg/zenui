//! 自定义属性延迟求值（`color-scheme`/`font-size`/`line-height`）、间接循环消解、脏集重算与主题回退展开。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use zenui_css::lexer::{CssToken, tokenize};

use super::calc_eval::CalcContext;
use super::color_eval::ColorEvalCtx;
use super::computed::CustomPropValue;
use super::facts::ResolveError;
use super::property::{CustomPropId, PropertyId};
use super::resolve::{MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_custom::{CustomLookup, CustomResolver, SlotState};
use super::resolve_var::{
    TokenSafeWriter, expand_attr_in_text, extract_active_referenced_custom_ids,
    extract_referenced_custom_ids, extract_top_level_var_targets, find_matching_paren,
    has_real_var_token, parse_single_wide_keyword, split_var_args, tarjan_cyclic_nodes,
};
use super::sheet::{PropertySyntax, RegisteredProperty};

/// 纯主题层（`ThemeVars` + `@property`）一次性 O(V+E) 拓扑归约后的条目状态。
#[derive(Clone, Debug)]
pub(super) enum ThemeResolved {
    /// 主题层求值有效（保留供直接使用的已校验值，以及供延迟重算/双轨字体缩放的展开无 `var()` 源文本）。
    Valid { value: String, expanded_raw: String },
    /// 引用了未在主题与 `@property` 中定义的缺失令牌（记录根因名供 `strict_theme_tokens` 透传）。
    MissingTheme(String),
    /// 主题层成环、超深、超长、语法非法或受 `inherits: false` 屏蔽且无合法初始值。
    Invalid,
}

enum ThemeSlot {
    Pending { raw: String, steps: usize },
    Done(ThemeResolved),
}

fn reduce_theme_slot_once(
    raw: &str,
    steps: usize,
    slots: &BTreeMap<CustomPropId, ThemeSlot>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    resolver: &CustomResolver<'_>,
) -> Option<ThemeSlot> {
    let Ok(tokens) = tokenize(raw) else {
        return Some(ThemeSlot::Done(ThemeResolved::Invalid));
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
                return Some(ThemeSlot::Done(ThemeResolved::Invalid));
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(raw, inner) else {
                return Some(ThemeSlot::Done(ThemeResolved::Invalid));
            };
            let target_id = PropertyId::try_from_css_name(&var_name)
                .ok()
                .and_then(|p| match p {
                    PropertyId::Custom(cid) => Some(cid),
                    PropertyId::Standard(_) => None,
                });
            let lookup = target_id.and_then(|cid| slots.get(&cid));
            match lookup {
                Some(ThemeSlot::Pending { .. }) => {
                    let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                    writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
                    i = close_idx + 1;
                    continue;
                }
                Some(ThemeSlot::Done(ThemeResolved::Valid { value, .. })) => {
                    let next_step = steps.saturating_add(1);
                    if next_step > MAX_VAR_DEPTH {
                        return Some(ThemeSlot::Done(ThemeResolved::Invalid));
                    }
                    max_steps = max_steps.max(next_step);
                    writer.push_substituted(value);
                    if writer.len() > MAX_VAR_EXPANDED_BYTES {
                        return Some(ThemeSlot::Done(ThemeResolved::Invalid));
                    }
                    changed = true;
                    i = close_idx + 1;
                    continue;
                }
                _ => {
                    // 未在 `ThemeVars` 中定义但在 `@property` 中已注册的依赖：取其校验后的初始值（不报 MissingTheme）。
                    let reg_fallback = if lookup.is_none()
                        && let Some(cid) = target_id
                        && let Some(d) = prop_defs.get(&cid)
                    {
                        Some(resolver.resolve_theme_initial_entry(d))
                    } else {
                        None
                    };
                    if let Some(ThemeResolved::Valid { value, .. }) = reg_fallback {
                        let next_step = steps.saturating_add(1);
                        if next_step > MAX_VAR_DEPTH {
                            return Some(ThemeSlot::Done(ThemeResolved::Invalid));
                        }
                        max_steps = max_steps.max(next_step);
                        writer.push_substituted(&value);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return Some(ThemeSlot::Done(ThemeResolved::Invalid));
                        }
                        changed = true;
                        i = close_idx + 1;
                        continue;
                    }
                    if let Some(fb_raw) = fb {
                        let next_step = steps.saturating_add(1);
                        if next_step > MAX_VAR_DEPTH {
                            return Some(ThemeSlot::Done(ThemeResolved::Invalid));
                        }
                        max_steps = max_steps.max(next_step);
                        writer.push_substituted(fb_raw);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return Some(ThemeSlot::Done(ThemeResolved::Invalid));
                        }
                        changed = true;
                        i = close_idx + 1;
                        continue;
                    }
                    return Some(ThemeSlot::Done(match (lookup, reg_fallback) {
                        (Some(ThemeSlot::Done(ThemeResolved::MissingTheme(m))), _) => {
                            ThemeResolved::MissingTheme(m.clone())
                        }
                        (None, None) => ThemeResolved::MissingTheme(var_name),
                        _ => ThemeResolved::Invalid,
                    }));
                }
            }
        }
        writer.push_literal(
            &tok.token,
            &raw[tok.span.offset..tok.span.offset + tok.span.len],
        );
        i += 1;
    }
    if changed {
        let next_raw = writer.into_string();
        if !has_real_var_token(&next_raw) {
            Some(ThemeSlot::Done(ThemeResolved::Valid {
                value: next_raw.clone(),
                expanded_raw: next_raw,
            }))
        } else {
            Some(ThemeSlot::Pending {
                raw: next_raw,
                steps: max_steps,
            })
        }
    } else if !has_real_var_token(writer.as_str()) {
        let text = writer.into_string();
        Some(ThemeSlot::Done(ThemeResolved::Valid {
            value: text.clone(),
            expanded_raw: text,
        }))
    } else {
        None
    }
}

impl<'a> CustomResolver<'a> {
    fn resolve_theme_initial_entry(&self, def: &RegisteredProperty) -> ThemeResolved {
        match def.initial_value.as_ref() {
            Some(init) if def.syntax != PropertySyntax::Universal => {
                match self.validate_typed_initial(&def.syntax, init) {
                    Some(norm) => ThemeResolved::Valid {
                        value: norm.clone(),
                        expanded_raw: norm,
                    },
                    None => ThemeResolved::Invalid,
                }
            }
            Some(init) => ThemeResolved::Valid {
                value: init.clone(),
                expanded_raw: init.clone(),
            },
            None => ThemeResolved::Invalid,
        }
    }

    fn finalize_theme_slot_value(&self, id: CustomPropId, raw: String) -> ThemeResolved {
        let def = self.prop_defs.get(&id);
        if parse_single_wide_keyword(&raw).is_some() {
            return def.map_or(ThemeResolved::Invalid, |d| {
                self.resolve_theme_initial_entry(d)
            });
        }
        let expanded = match expand_attr_in_text(&raw, self.facts) {
            Some(s) => s,
            None => {
                return def.map_or(ThemeResolved::Invalid, |d| {
                    self.resolve_theme_initial_entry(d)
                });
            }
        };
        if let Some(d) = def
            && d.syntax != PropertySyntax::Universal
        {
            return match self.validate_typed_custom(&d.syntax, &expanded) {
                Some(norm) => ThemeResolved::Valid {
                    value: norm,
                    expanded_raw: raw,
                },
                None => self.resolve_theme_initial_entry(d),
            };
        }
        ThemeResolved::Valid {
            value: expanded,
            expanded_raw: raw,
        }
    }

    fn finalize_theme_failure(&self, id: CustomPropId, failed: ThemeResolved) -> ThemeResolved {
        if let ThemeResolved::MissingTheme(_) = failed
            && self.env.strict_theme_tokens
        {
            return failed;
        }
        if let Some(d) = self.prop_defs.get(&id) {
            self.resolve_theme_initial_entry(d)
        } else {
            failed
        }
    }

    /// 一次性按 O(V + E) 拓扑就绪队列 + Tarjan SCC 求值纯主题层（仅读 `env.theme_vars` 与 `prop_defs`，
    /// 绝不混入元素局部声明或非根祖先的 `inherited.custom_props`）。
    fn ensure_theme_resolved(&mut self) {
        if self.resolved_theme.is_some() {
            return;
        }
        let mut slots: BTreeMap<CustomPropId, ThemeSlot> = BTreeMap::new();
        let mut pending_set: BTreeSet<CustomPropId> = BTreeSet::new();

        for (id, raw) in self.env.theme_vars.iter() {
            if let Some(d) = self.prop_defs.get(&id)
                && !d.inherits
            {
                slots.insert(id, ThemeSlot::Done(self.resolve_theme_initial_entry(d)));
                continue;
            }
            if !has_real_var_token(raw) {
                let done = self.finalize_theme_slot_value(id, raw.to_owned());
                slots.insert(id, ThemeSlot::Done(done));
            } else {
                pending_set.insert(id);
                slots.insert(
                    id,
                    ThemeSlot::Pending {
                        raw: raw.to_owned(),
                        steps: 0,
                    },
                );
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
                let mut targets = extract_top_level_var_targets(raw);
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
                let Some((raw, steps)) = slots.get(&id).and_then(|s| match s {
                    ThemeSlot::Pending { raw, steps } => Some((raw.clone(), *steps)),
                    ThemeSlot::Done(_) => None,
                }) else {
                    pending_set.remove(&id);
                    continue;
                };
                match reduce_theme_slot_once(&raw, steps, &slots, self.prop_defs, self) {
                    Some(ThemeSlot::Pending {
                        raw: next_raw,
                        steps: next_steps,
                    }) => {
                        slots.insert(
                            id,
                            ThemeSlot::Pending {
                                raw: next_raw,
                                steps: next_steps,
                            },
                        );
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
                    Some(ThemeSlot::Done(ThemeResolved::Valid { expanded_raw, .. })) => {
                        let done = self.finalize_theme_slot_value(id, expanded_raw);
                        slots.insert(id, ThemeSlot::Done(done));
                        wake_completed(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut remaining_wait,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    Some(ThemeSlot::Done(failed)) => {
                        let done = self.finalize_theme_failure(id, failed);
                        slots.insert(id, ThemeSlot::Done(done));
                        wake_completed(
                            id,
                            &mut pending_set,
                            &mut waiters,
                            &mut remaining_wait,
                            &mut ready,
                            &mut in_queue,
                        );
                    }
                    None => {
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
                for target in extract_top_level_var_targets(raw) {
                    if let Some(&v) = idx_of.get(&target) {
                        adj[u].push(v);
                    }
                }
            }
            let cyclic = tarjan_cyclic_nodes(&adj);
            if cyclic.is_empty() {
                for id in rem_pending {
                    let done = self.finalize_theme_failure(id, ThemeResolved::Invalid);
                    slots.insert(id, ThemeSlot::Done(done));
                    pending_set.remove(&id);
                }
                break;
            }
            for node_idx in cyclic {
                let cid = rem_pending[node_idx];
                let done = self.finalize_theme_failure(cid, ThemeResolved::Invalid);
                slots.insert(cid, ThemeSlot::Done(done));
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

        let resolved: BTreeMap<CustomPropId, ThemeResolved> = slots
            .into_iter()
            .filter_map(|(id, slot)| match slot {
                ThemeSlot::Done(entry) => Some((id, entry)),
                ThemeSlot::Pending { .. } => None,
            })
            .collect();
        self.resolved_theme = Some(resolved);
    }

    /// 统一从纯主题层表读取 `ThemeVars` 条目并完成延迟队列（`light-dark()` / `em` / `lh` / 根 `rlh`）
    /// 与双轨未缩放缓存登记；常规无 `attr()` 的未注册条目直接 O(1) 返回，零重复词法扫描。
    pub(super) fn resolve_theme_var_fallback(
        &mut self,
        root_id: CustomPropId,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> CustomPropValue {
        self.clear_deferred(root_id);
        self.ensure_theme_resolved();
        let entry = self
            .resolved_theme
            .as_ref()
            .and_then(|m| m.get(&root_id))
            .cloned();
        match entry {
            Some(ThemeResolved::Valid {
                value,
                expanded_raw,
            }) => {
                self.missing_theme_causes.remove(&root_id);
                self.cycle_broken.remove(&root_id);
                if def.is_none()
                    && !self.needs_text_scale_track()
                    && !expanded_raw
                        .as_bytes()
                        .windows(5)
                        .any(|w| w.eq_ignore_ascii_case(b"attr("))
                {
                    return CustomPropValue::Valid(value);
                }
                let (val, failed) = self.finalize_raw_value(
                    root_id,
                    &expanded_raw,
                    def,
                    override_calc,
                    override_color,
                    true,
                );
                if !failed
                    && (self.deferred_color_scheme.contains(&root_id)
                        || self.deferred_font_rel.contains(&root_id)
                        || self.deferred_lh_rel.contains(&root_id))
                {
                    self.winning_source_raw
                        .insert(root_id, (expanded_raw, true));
                }
                val
            }
            Some(ThemeResolved::MissingTheme(missing)) => {
                self.missing_theme_causes.insert(root_id, missing);
                if def.is_some() {
                    self.resolve_initial_value(root_id, def)
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                    CustomPropValue::GuaranteedInvalid
                }
            }
            Some(ThemeResolved::Invalid) | None => {
                self.missing_theme_causes.remove(&root_id);
                if def.is_some() {
                    self.resolve_initial_value(root_id, def)
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                    CustomPropValue::GuaranteedInvalid
                }
            }
        }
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
    /// 若构成循环，计算精确的 `forward ∩ backward` 环成员集合并将全部环上属性永久标记循环失效。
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
            let from_theme = self.winning_source_raw.get(&id).is_some_and(|(_, ft)| *ft);
            self.cycle_broken.insert(id);
            self.winning_source_raw.remove(&id);
            self.deferred_color_scheme.remove(&id);
            self.deferred_font_rel.remove(&id);
            self.deferred_lh_rel.remove(&id);
            if let Some(entry) = self.winners.get_mut(&id) {
                entry.2 = true;
            }
            let def = self.prop_defs.get(&id).cloned();
            let fb = if from_theme {
                if let Some(ref d) = def {
                    self.resolve_initial_value(id, Some(d))
                } else {
                    self.font_size_custom_unscaled.remove(&id);
                    CustomPropValue::GuaranteedInvalid
                }
            } else if let Some(ref d) = def {
                self.resolve_unset_value(id, Some(d), Some(calc), Some(color_ctx))
            } else {
                self.font_size_custom_unscaled.remove(&id);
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
        for (&id, (raw, _)) in &self.winning_source_raw {
            if self.cycle_broken.contains(&id) || (!include_roots && roots.contains(&id)) {
                continue;
            }
            for target in extract_referenced_custom_ids(raw) {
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
            self.clear_deferred(id);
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
}
