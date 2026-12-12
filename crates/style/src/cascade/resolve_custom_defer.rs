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
    TokenSafeWriter, extract_active_referenced_custom_ids, extract_referenced_custom_ids,
    extract_top_level_var_targets, find_matching_paren, has_real_var_token, split_var_args,
    tarjan_cyclic_nodes,
};
use super::sheet::{PropertySyntax, RegisteredProperty};

enum ThemeExpand {
    Ok(String),
    MissingTheme(String),
    Invalid,
}

enum ThemeSlot {
    Pending { raw: String, steps: usize },
    Valid(String),
    MissingTheme(String),
    Invalid,
}

fn reduce_theme_slot_once(
    raw: &str,
    steps: usize,
    slots: &BTreeMap<CustomPropId, ThemeSlot>,
) -> Option<ThemeSlot> {
    let Ok(tokens) = tokenize(raw) else {
        return Some(ThemeSlot::Invalid);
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
                return Some(ThemeSlot::Invalid);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(raw, inner) else {
                return Some(ThemeSlot::Invalid);
            };
            let lookup = PropertyId::try_from_css_name(&var_name)
                .ok()
                .and_then(|p| match p {
                    PropertyId::Custom(cid) => slots.get(&cid),
                    PropertyId::Standard(_) => None,
                });
            match lookup {
                Some(ThemeSlot::Pending { .. }) => {
                    let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                    writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
                    i = close_idx + 1;
                    continue;
                }
                Some(ThemeSlot::Valid(rep)) => {
                    let next_step = steps.saturating_add(1);
                    if next_step > MAX_VAR_DEPTH {
                        return Some(ThemeSlot::Invalid);
                    }
                    max_steps = max_steps.max(next_step);
                    writer.push_substituted(rep);
                    if writer.len() > MAX_VAR_EXPANDED_BYTES {
                        return Some(ThemeSlot::Invalid);
                    }
                    changed = true;
                    i = close_idx + 1;
                    continue;
                }
                Some(ThemeSlot::Invalid) | Some(ThemeSlot::MissingTheme(_)) | None => {
                    if let Some(fb_raw) = fb {
                        let next_step = steps.saturating_add(1);
                        if next_step > MAX_VAR_DEPTH {
                            return Some(ThemeSlot::Invalid);
                        }
                        max_steps = max_steps.max(next_step);
                        writer.push_substituted(fb_raw);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return Some(ThemeSlot::Invalid);
                        }
                        changed = true;
                        i = close_idx + 1;
                        continue;
                    }
                    return Some(match lookup {
                        Some(ThemeSlot::MissingTheme(m)) => ThemeSlot::MissingTheme(m.clone()),
                        None => ThemeSlot::MissingTheme(var_name),
                        _ => ThemeSlot::Invalid,
                    });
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
            Some(ThemeSlot::Valid(next_raw))
        } else {
            Some(ThemeSlot::Pending {
                raw: next_raw,
                steps: max_steps,
            })
        }
    } else if !has_real_var_token(writer.as_str()) {
        Some(ThemeSlot::Valid(writer.into_string()))
    } else {
        None
    }
}

impl<'a> CustomResolver<'a> {
    /// 将回退命中的 `ThemeVars` 条目统一交由 `finalize_raw_value` 完成 `@property` 校验、
    /// 延迟队列登记（`light-dark()` / `em` / `lh` / 根 `rlh`）与双轨未缩放缓存同步。
    pub(super) fn resolve_theme_var_fallback(
        &mut self,
        root_id: CustomPropId,
        theme_raw: &str,
        def: Option<&RegisteredProperty>,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> CustomPropValue {
        self.clear_deferred(root_id);
        let expanded = match self.expand_theme_var_graph(root_id, theme_raw) {
            ThemeExpand::Ok(text) => {
                self.missing_theme_causes.remove(&root_id);
                text
            }
            ThemeExpand::MissingTheme(missing) => {
                self.missing_theme_causes.insert(root_id, missing);
                return if def.is_some() {
                    self.resolve_initial_value(root_id, def)
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                    CustomPropValue::GuaranteedInvalid
                };
            }
            ThemeExpand::Invalid => {
                self.missing_theme_causes.remove(&root_id);
                return if def.is_some() {
                    self.resolve_initial_value(root_id, def)
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                    CustomPropValue::GuaranteedInvalid
                };
            }
        };
        // 若先前的作者声明因循环断环回退至此，合法主题回退值不应被旧 `cycle_broken` 标记阻止后续延迟定稿。
        self.cycle_broken.remove(&root_id);
        let (val, failed) =
            self.finalize_raw_value(root_id, &expanded, def, override_calc, override_color, true);
        if !failed
            && (self.deferred_color_scheme.contains(&root_id)
                || self.deferred_font_rel.contains(&root_id)
                || self.deferred_lh_rel.contains(&root_id))
        {
            self.winning_source_raw.insert(root_id, (expanded, true));
        }
        val
    }

    fn expand_theme_var_graph(&self, root_id: CustomPropId, theme_raw: &str) -> ThemeExpand {
        if !has_real_var_token(theme_raw) {
            return ThemeExpand::Ok(theme_raw.to_owned());
        }
        let mut slots: BTreeMap<CustomPropId, ThemeSlot> = BTreeMap::new();
        let mut discover: VecDeque<CustomPropId> = VecDeque::new();
        slots.insert(
            root_id,
            ThemeSlot::Pending {
                raw: theme_raw.to_owned(),
                steps: 0,
            },
        );
        discover.push_back(root_id);
        while let Some(cur) = discover.pop_front() {
            let Some(ThemeSlot::Pending { raw, .. }) = slots.get(&cur) else {
                continue;
            };
            let refs = extract_referenced_custom_ids(raw);
            for dep in refs {
                if slots.contains_key(&dep) {
                    continue;
                }
                let slot = if let Some(val) = self
                    .inherited
                    .custom_props
                    .as_ref()
                    .and_then(|cp| cp.values.get(&dep))
                {
                    match val {
                        CustomPropValue::Valid(s) => ThemeSlot::Valid(s.clone()),
                        CustomPropValue::GuaranteedInvalid => ThemeSlot::Invalid,
                    }
                } else if let Some(raw_next) = self.env.theme_vars.get(dep) {
                    if !has_real_var_token(raw_next) {
                        ThemeSlot::Valid(raw_next.to_owned())
                    } else {
                        discover.push_back(dep);
                        ThemeSlot::Pending {
                            raw: raw_next.to_owned(),
                            steps: 0,
                        }
                    }
                } else if let Some(prop_def) = self.prop_defs.get(&dep) {
                    match prop_def.initial_value.as_ref() {
                        Some(init) if prop_def.syntax != PropertySyntax::Universal => {
                            match self.validate_typed_initial(&prop_def.syntax, init) {
                                Some(norm) => ThemeSlot::Valid(norm),
                                None => ThemeSlot::Invalid,
                            }
                        }
                        Some(init) => ThemeSlot::Valid(init.clone()),
                        None => ThemeSlot::Invalid,
                    }
                } else {
                    ThemeSlot::MissingTheme(dep.as_str().to_owned())
                };
                slots.insert(dep, slot);
            }
        }

        loop {
            if !matches!(slots.get(&root_id), Some(ThemeSlot::Pending { .. })) {
                break;
            }
            let pending_ids: Vec<CustomPropId> = slots
                .iter()
                .filter_map(|(&id, s)| matches!(s, ThemeSlot::Pending { .. }).then_some(id))
                .collect();
            if pending_ids.is_empty() {
                break;
            }
            let mut progressed = false;
            for &id in &pending_ids {
                let Some(ThemeSlot::Pending { raw, steps }) = slots.get(&id).map(|s| match s {
                    ThemeSlot::Pending { raw, steps } => ThemeSlot::Pending {
                        raw: raw.clone(),
                        steps: *steps,
                    },
                    _ => unreachable!(),
                }) else {
                    continue;
                };
                let next_slot = reduce_theme_slot_once(&raw, steps, &slots);
                if let Some(updated) = next_slot {
                    slots.insert(id, updated);
                    progressed = true;
                }
            }
            if progressed {
                continue;
            }
            // 无进展时对剩余活跃 `var()` 依赖图求 Tarjan SCC，所有位于强连通分量中的主题变量一并判定失效，
            // 非环下游节点在下一轮按其 fallback 正常收口。
            let rem_pending: Vec<CustomPropId> = slots
                .iter()
                .filter_map(|(&id, s)| matches!(s, ThemeSlot::Pending { .. }).then_some(id))
                .collect();
            if rem_pending.is_empty() {
                break;
            }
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
                    slots.insert(id, ThemeSlot::Invalid);
                }
                break;
            }
            for node_idx in cyclic {
                slots.insert(rem_pending[node_idx], ThemeSlot::Invalid);
            }
        }

        match slots.remove(&root_id) {
            Some(ThemeSlot::Valid(s)) => ThemeExpand::Ok(s),
            Some(ThemeSlot::MissingTheme(m)) => ThemeExpand::MissingTheme(m),
            _ => ThemeExpand::Invalid,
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
