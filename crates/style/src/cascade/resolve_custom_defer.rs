//! 自定义属性延迟求值（`color-scheme`/`font-size`/`line-height`）、间接循环消解、脏集重算与主题回退展开。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::CssWideKeyword;

use super::calc_eval::CalcContext;
use super::color_eval::ColorEvalCtx;
use super::computed::CustomPropValue;
use super::facts::ResolveError;
use super::property::{CustomPropId, PropertyId, StandardProperty};
use super::property_syntax::{
    contains_font_relative_unit, contains_lh_unit, contains_light_dark_fn, contains_rlh_unit,
    contains_root_font_relative_unit, validate_syntax_value,
};
use super::resolve::{MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_custom::{CustomLookup, CustomResolver, SlotState, is_typed_registration};
use super::resolve_var::{
    ParsedAttrCall, TokenSafeWriter, contains_attr_call_ascii, expand_attr_in_text,
    expand_attr_in_text_skip_var, extract_active_referenced_custom_ids,
    extract_referenced_custom_ids, extract_top_level_var_targets, find_matching_paren,
    has_real_var_token, parse_attr_call, parse_single_wide_keyword, split_var_args,
    tarjan_cyclic_nodes, unscale_px_tokens,
};
use super::sheet::{PropertySyntax, RegisteredProperty};

const DEFER_COLOR_SCHEME: u8 = 1 << 0;
const DEFER_FONT_REL: u8 = 1 << 1;
const DEFER_LH_REL: u8 = 1 << 2;

/// 纯主题层（`ThemeVars` + `@property`）一次性 O(V+E) 拓扑归约后的条目状态。
#[derive(Clone, Debug)]
pub(super) enum ThemeResolved {
    /// 主题层求值有效：保留供 O(1) 读取的静态值、保留延迟依赖 `var()` 边的源文本、
    /// 精确 3 桶延迟掩码（`color-scheme` / `font-size` / `line-height`），
    /// 以及 `text_scale != 1.0` 时的预去缩放字体轨道串。
    Valid {
        value: String,
        deferred_raw: String,
        deferred_flags: u8,
        font_size_unscaled: Option<String>,
    },
    /// 引用了未在主题与 `@property` 中定义的缺失令牌（记录根因名供 `strict_theme_tokens` 透传）。
    MissingTheme(String),
    /// 主题层成环、超深、超长或语法非法且无合法初始值。
    Invalid,
}

enum ThemeSlot {
    Pending {
        raw: String,
        deferred_raw: String,
        fs_raw: Option<String>,
        deferred_flags: u8,
        steps: usize,
    },
    Done(ThemeResolved),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeSubMode {
    Layout,
    Deferred,
    FontSize,
}

enum StreamOutcome {
    Done(String, u8, bool),
    Pending(String, usize, u8, bool),
    Failed(ThemeResolved),
    NoChange,
}

fn reduce_theme_stream(
    raw: &str,
    steps: usize,
    mode: ThemeSubMode,
    slots: &BTreeMap<CustomPropId, ThemeSlot>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    resolver: &CustomResolver<'_>,
) -> StreamOutcome {
    let Ok(tokens) = tokenize(raw) else {
        return StreamOutcome::Failed(ThemeResolved::Invalid);
    };
    let mut writer = TokenSafeWriter::with_capacity(raw.len());
    let mut changed = false;
    let mut saw_deferred: u8 = 0;
    let mut saw_fs_diff = false;
    let mut max_steps = steps;
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return StreamOutcome::Failed(ThemeResolved::Invalid);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(raw, inner) else {
                return StreamOutcome::Failed(ThemeResolved::Invalid);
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
                Some(ThemeSlot::Done(ThemeResolved::Valid {
                    value,
                    deferred_flags: dep_flags,
                    font_size_unscaled,
                    ..
                })) => {
                    // 非根虚拟主题消费方不继承 `inherits: false` 属性，因此仅当依赖可继承（或未注册）时才传递延迟边。
                    let propagated_flags = if *dep_flags != 0
                        && target_id
                            .and_then(|cid| prop_defs.get(&cid))
                            .is_none_or(|d| d.inherits)
                    {
                        *dep_flags
                    } else {
                        0
                    };
                    if propagated_flags != 0 {
                        saw_deferred |= propagated_flags;
                        if mode == ThemeSubMode::Deferred {
                            let end_off =
                                tokens[close_idx].span.offset + tokens[close_idx].span.len;
                            writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
                            i = close_idx + 1;
                            continue;
                        }
                    }
                    if font_size_unscaled.is_some() {
                        saw_fs_diff = true;
                    }
                    let next_step = steps.saturating_add(1);
                    if next_step > MAX_VAR_DEPTH {
                        return StreamOutcome::Failed(ThemeResolved::Invalid);
                    }
                    max_steps = max_steps.max(next_step);
                    let rep = if mode == ThemeSubMode::FontSize {
                        font_size_unscaled.as_deref().unwrap_or(value.as_str())
                    } else {
                        value.as_str()
                    };
                    writer.push_substituted(rep);
                    if writer.len() > MAX_VAR_EXPANDED_BYTES {
                        return StreamOutcome::Failed(ThemeResolved::Invalid);
                    }
                    changed = true;
                    i = close_idx + 1;
                    continue;
                }
                _ => {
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
                            return StreamOutcome::Failed(ThemeResolved::Invalid);
                        }
                        max_steps = max_steps.max(next_step);
                        writer.push_substituted(&value);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return StreamOutcome::Failed(ThemeResolved::Invalid);
                        }
                        changed = true;
                        i = close_idx + 1;
                        continue;
                    }
                    if let Some(fb_raw) = fb {
                        let next_step = steps.saturating_add(1);
                        if next_step > MAX_VAR_DEPTH {
                            return StreamOutcome::Failed(ThemeResolved::Invalid);
                        }
                        let Some(expanded_fb) =
                            expand_attr_in_text_skip_var(fb_raw, resolver.facts)
                        else {
                            return StreamOutcome::Failed(ThemeResolved::Invalid);
                        };
                        max_steps = max_steps.max(next_step);
                        if !expanded_fb.is_empty() {
                            writer.push_substituted(&expanded_fb);
                        }
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return StreamOutcome::Failed(ThemeResolved::Invalid);
                        }
                        changed = true;
                        i = close_idx + 1;
                        continue;
                    }
                    return StreamOutcome::Failed(match (lookup, reg_fallback) {
                        (Some(ThemeSlot::Done(ThemeResolved::MissingTheme(m))), _) => {
                            ThemeResolved::MissingTheme(m.clone())
                        }
                        (None, None) => ThemeResolved::MissingTheme(var_name),
                        _ => ThemeResolved::Invalid,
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
            StreamOutcome::Done(next_raw, saw_deferred, saw_fs_diff)
        } else {
            StreamOutcome::Pending(next_raw, max_steps, saw_deferred, saw_fs_diff)
        }
    } else if !has_real_var_token(writer.as_str()) {
        StreamOutcome::Done(writer.into_string(), saw_deferred, saw_fs_diff)
    } else {
        StreamOutcome::NoChange
    }
}

#[allow(clippy::too_many_arguments)]
fn reduce_theme_slot_once(
    raw: &str,
    deferred_raw: &str,
    fs_raw: Option<&str>,
    deferred_flags: u8,
    steps: usize,
    slots: &BTreeMap<CustomPropId, ThemeSlot>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    resolver: &CustomResolver<'_>,
) -> Option<ThemeSlot> {
    let layout = reduce_theme_stream(raw, steps, ThemeSubMode::Layout, slots, prop_defs, resolver);
    let (next_raw, next_steps, done_layout, saw_def, saw_fs) = match layout {
        StreamOutcome::Done(s, sd, sf) => (s, steps, true, sd, sf),
        StreamOutcome::Pending(s, ns, sd, sf) => (s, ns, false, sd, sf),
        StreamOutcome::Failed(err) => return Some(ThemeSlot::Done(err)),
        StreamOutcome::NoChange => return None,
    };
    let next_dep_flags = deferred_flags | saw_def;
    let next_deferred_raw = if next_dep_flags != 0 {
        match reduce_theme_stream(
            deferred_raw,
            steps,
            ThemeSubMode::Deferred,
            slots,
            prop_defs,
            resolver,
        ) {
            StreamOutcome::Done(s, _, _) | StreamOutcome::Pending(s, _, _, _) => s,
            StreamOutcome::NoChange => deferred_raw.to_owned(),
            StreamOutcome::Failed(_) => next_raw.clone(),
        }
    } else {
        next_raw.clone()
    };
    let next_fs_raw = fs_raw.map(|fs_src| {
        if saw_fs || fs_src != raw {
            match reduce_theme_stream(
                fs_src,
                steps,
                ThemeSubMode::FontSize,
                slots,
                prop_defs,
                resolver,
            ) {
                StreamOutcome::Done(s, _, _) | StreamOutcome::Pending(s, _, _, _) => s,
                StreamOutcome::NoChange => fs_src.to_owned(),
                StreamOutcome::Failed(_) => next_raw.clone(),
            }
        } else {
            next_raw.clone()
        }
    });
    if done_layout {
        Some(ThemeSlot::Done(ThemeResolved::Valid {
            value: next_raw,
            deferred_raw: next_deferred_raw,
            deferred_flags: next_dep_flags,
            font_size_unscaled: next_fs_raw,
        }))
    } else {
        Some(ThemeSlot::Pending {
            raw: next_raw,
            deferred_raw: next_deferred_raw,
            fs_raw: next_fs_raw,
            deferred_flags: next_dep_flags,
            steps: next_steps,
        })
    }
}

impl<'a> CustomResolver<'a> {
    fn resolve_theme_initial_entry(&self, def: &RegisteredProperty) -> ThemeResolved {
        match def.initial_value.as_ref() {
            Some(init) if def.syntax != PropertySyntax::Universal => {
                match self.validate_typed_initial(&def.syntax, init) {
                    Some(norm) => ThemeResolved::Valid {
                        value: norm.clone(),
                        deferred_raw: norm,
                        deferred_flags: 0,
                        font_size_unscaled: None,
                    },
                    None => ThemeResolved::Invalid,
                }
            }
            Some(init) => ThemeResolved::Valid {
                value: init.clone(),
                deferred_raw: init.clone(),
                deferred_flags: 0,
                font_size_unscaled: None,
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
        let fs_src = fs_raw?;
        let fs_expanded = expand_attr_in_text(&fs_src, self.facts).unwrap_or(fs_src);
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
        deferred_raw: String,
        fs_raw: Option<String>,
        dep_flags: u8,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> ThemeResolved {
        let def = self.prop_defs.get(&id);
        if parse_single_wide_keyword(&raw).is_some() {
            return def.map_or(ThemeResolved::Invalid, |d| {
                self.resolve_theme_initial_entry(d)
            });
        }
        let expanded = match expand_attr_in_text(&raw, self.facts) {
            Some(s) => s,
            None => {
                return if let Some(d) = def
                    && d.syntax != PropertySyntax::Universal
                {
                    self.resolve_theme_initial_entry(d)
                } else {
                    ThemeResolved::Invalid
                };
            }
        };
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
                    let next_deferred_raw = if self_flags != 0 && dep_flags == 0 {
                        raw
                    } else {
                        deferred_raw
                    };
                    ThemeResolved::Valid {
                        value: norm,
                        deferred_raw: next_deferred_raw,
                        deferred_flags: dep_flags | self_flags,
                        font_size_unscaled,
                    }
                }
                None => self.resolve_theme_initial_entry(d),
            };
        }
        let font_size_unscaled = self.compute_theme_font_size_unscaled(&expanded, fs_raw, None);
        ThemeResolved::Valid {
            value: expanded,
            deferred_raw,
            deferred_flags: dep_flags,
            font_size_unscaled,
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

    fn ensure_theme_resolved(&mut self) {
        if self.resolved_theme.is_some() {
            return;
        }
        self.resolved_theme = Some(self.compute_resolved_theme(None, None));
    }

    /// 一次性按 O(V + E) 拓扑就绪队列 + Tarjan SCC 求值纯主题层（仅读 `env.theme_vars` 与 `prop_defs`，
    /// 绝不混入元素局部声明或非根祖先的 `inherited.custom_props`）。
    fn compute_resolved_theme(
        &self,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> BTreeMap<CustomPropId, ThemeResolved> {
        let mut slots: BTreeMap<CustomPropId, ThemeSlot> = BTreeMap::new();
        let mut pending_set: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut theme_revert_depth: BTreeMap<CustomPropId, usize> = BTreeMap::new();

        let track_fs = self.needs_text_scale_track();
        for (id, raw) in self.env.theme_vars.iter() {
            if self.theme_cycle_broken.contains(&id) {
                let done = self.finalize_theme_failure(id, ThemeResolved::Invalid);
                slots.insert(id, ThemeSlot::Done(done));
                continue;
            }
            let Some(pre) = self.unwind_theme_attr_and_revert(id, raw, &mut theme_revert_depth)
            else {
                let done = self.finalize_theme_failure(id, ThemeResolved::Invalid);
                slots.insert(id, ThemeSlot::Done(done));
                continue;
            };
            if !has_real_var_token(&pre) {
                let done = self.finalize_theme_slot_value(
                    id,
                    pre.clone(),
                    pre.clone(),
                    track_fs.then_some(pre),
                    0,
                    override_calc,
                    override_color,
                );
                slots.insert(id, ThemeSlot::Done(done));
            } else {
                pending_set.insert(id);
                slots.insert(
                    id,
                    ThemeSlot::Pending {
                        raw: pre.clone(),
                        deferred_raw: pre.clone(),
                        fs_raw: track_fs.then_some(pre),
                        deferred_flags: 0,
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
                let Some((raw, deferred_raw, fs_raw, deferred_flags, steps)) =
                    slots.get(&id).and_then(|s| match s {
                        ThemeSlot::Pending {
                            raw,
                            deferred_raw,
                            fs_raw,
                            deferred_flags,
                            steps,
                        } => Some((
                            raw.clone(),
                            deferred_raw.clone(),
                            fs_raw.clone(),
                            *deferred_flags,
                            *steps,
                        )),
                        ThemeSlot::Done(_) => None,
                    })
                else {
                    pending_set.remove(&id);
                    continue;
                };
                match reduce_theme_slot_once(
                    &raw,
                    &deferred_raw,
                    fs_raw.as_deref(),
                    deferred_flags,
                    steps,
                    &slots,
                    self.prop_defs,
                    self,
                ) {
                    Some(next_pending @ ThemeSlot::Pending { .. }) => {
                        slots.insert(id, next_pending);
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
                    Some(ThemeSlot::Done(ThemeResolved::Valid {
                        value: next_raw,
                        deferred_raw: next_def_raw,
                        deferred_flags: next_dep_flags,
                        font_size_unscaled: next_fs_raw,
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
                                    slots.insert(id, ThemeSlot::Done(done));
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
                                if has_real_var_token(&next_fb) {
                                    slots.insert(
                                        id,
                                        ThemeSlot::Pending {
                                            raw: next_fb.clone(),
                                            deferred_raw: next_fb.clone(),
                                            fs_raw: track_fs.then_some(next_fb),
                                            deferred_flags: 0,
                                            steps: 0,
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
                                    continue;
                                }
                                let done = self.finalize_theme_slot_value(
                                    id,
                                    next_fb.clone(),
                                    next_fb.clone(),
                                    track_fs.then_some(next_fb),
                                    0,
                                    override_calc,
                                    override_color,
                                );
                                slots.insert(id, ThemeSlot::Done(done));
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
                            override_calc,
                            override_color,
                        );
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

        slots
            .into_iter()
            .filter_map(|(id, slot)| match slot {
                ThemeSlot::Done(entry) => Some((id, entry)),
                ThemeSlot::Pending { .. } => None,
            })
            .collect()
    }

    fn refresh_resolved_theme_if_needed(
        &mut self,
        roots: &BTreeSet<CustomPropId>,
        calc: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) {
        if self.resolved_theme.is_some()
            && roots
                .iter()
                .any(|id| self.winning_source_raw.get(id).is_some_and(|(_, ft)| *ft))
        {
            self.resolved_theme = Some(self.compute_resolved_theme(Some(calc), Some(color_ctx)));
        }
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
                deferred_raw,
                deferred_flags,
                font_size_unscaled,
            }) => {
                self.missing_theme_causes.remove(&root_id);
                self.cycle_broken.remove(&root_id);
                if let Some(u) = font_size_unscaled {
                    self.font_size_custom_unscaled.insert(root_id, u);
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                }
                if deferred_flags == 0
                    && !deferred_raw.contains('\\')
                    && !contains_attr_call_ascii(&deferred_raw)
                {
                    return CustomPropValue::Valid(value);
                }
                if has_real_var_token(&deferred_raw) {
                    if (deferred_flags & DEFER_COLOR_SCHEME) != 0 {
                        self.deferred_color_scheme.insert(root_id);
                    }
                    if (deferred_flags & DEFER_LH_REL) != 0 && !self.line_height_finalized {
                        self.deferred_lh_rel.insert(root_id);
                    } else if (deferred_flags & DEFER_FONT_REL) != 0 && !self.font_size_finalized {
                        self.deferred_font_rel.insert(root_id);
                    }
                    self.winning_source_raw
                        .insert(root_id, (deferred_raw, true));
                    return CustomPropValue::Valid(value);
                }
                let (val, failed) = self.finalize_raw_value(
                    root_id,
                    &deferred_raw,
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
                        .insert(root_id, (deferred_raw, true));
                }
                val
            }
            Some(ThemeResolved::MissingTheme(missing)) => {
                self.missing_theme_causes.insert(root_id, missing);
                if is_typed_registration(def) {
                    self.resolve_initial_value(root_id, def)
                } else {
                    self.font_size_custom_unscaled.remove(&root_id);
                    CustomPropValue::GuaranteedInvalid
                }
            }
            Some(ThemeResolved::Invalid) | None => {
                self.missing_theme_causes.remove(&root_id);
                if is_typed_registration(def) {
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
        self.refresh_resolved_theme_if_needed(&roots, calc, color_ctx);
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
        let expanded = self
            .expand_non_deferred_for_font(raw, include_font_rel, 0, false, &mut spans)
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

    fn expand_non_deferred_for_font(
        &self,
        raw: &str,
        include_font_rel: bool,
        depth: usize,
        from_theme_ctx: bool,
        spans: &mut Vec<(CustomPropId, usize, usize)>,
    ) -> Option<(String, bool)> {
        if depth > MAX_VAR_DEPTH {
            return None;
        }
        let tokens = tokenize(raw).ok()?;
        let mut writer = TokenSafeWriter::with_capacity(raw.len());
        let mut hit_deferred = false;
        let mut i = 0;
        while i < tokens.len() {
            let tok = &tokens[i];
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("var")
                && let Some(close_idx) = find_matching_paren(&tokens, i)
            {
                let inner = &tokens[i + 1..close_idx];
                if let Some((var_name, fb)) = split_var_args(raw, inner) {
                    let cid = PropertyId::try_from_css_name(&var_name)
                        .ok()
                        .and_then(|p| match p {
                            PropertyId::Custom(id) => Some(id),
                            PropertyId::Standard(_) => None,
                        });
                    let is_direct_deferred = cid.is_some_and(|id| {
                        self.deferred_lh_rel.contains(&id)
                            || (include_font_rel && self.deferred_font_rel.contains(&id))
                    });
                    if is_direct_deferred {
                        hit_deferred = true;
                        let end_off = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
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
                        CustomLookup::Valid(val) => {
                            let src_info =
                                cid.and_then(|id| {
                                    self.winning_source_raw.get(&id).and_then(|(src, ft)| {
                                        (!from_theme_ctx || self.facts.is_root() || *ft)
                                            .then_some((id, src.as_str(), *ft))
                                    })
                                });
                            if let Some((id, src, next_ft)) = src_info
                                && has_real_var_token(src)
                            {
                                let mut nested_spans = Vec::new();
                                let (sub, nested_hit_deferred) = self
                                    .expand_non_deferred_for_font(
                                        src,
                                        include_font_rel,
                                        depth + 1,
                                        next_ft,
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
                    i = close_idx + 1;
                    continue;
                }
            }
            if let CssToken::Function(name) = &tok.token
                && name.eq_ignore_ascii_case("attr")
                && let Some(close_idx) = find_matching_paren(&tokens, i)
            {
                let inner = &tokens[i + 1..close_idx];
                let parsed = parse_attr_call(raw, inner, self.facts, depth)?;
                match parsed {
                    ParsedAttrCall::Present(rep) => writer.push_substituted(&rep),
                    ParsedAttrCall::EmptyString => writer.push_substituted("\"\""),
                    ParsedAttrCall::EmptyFallback => {}
                    ParsedAttrCall::Fallback(fb_raw) => {
                        let mut nested_spans = Vec::new();
                        let (sub, nested_hit_deferred) = self.expand_non_deferred_for_font(
                            fb_raw,
                            include_font_rel,
                            depth + 1,
                            from_theme_ctx,
                            &mut nested_spans,
                        )?;
                        if !sub.is_empty() {
                            writer.push_substituted(&sub);
                        }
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
                i = close_idx + 1;
                continue;
            }
            writer.push_literal(
                &tok.token,
                &raw[tok.span.offset..tok.span.offset + tok.span.len],
            );
            i += 1;
        }
        Some((writer.into_string(), hit_deferred))
    }

    /// 在隔离主题求值路径中迭代展开顶层 `attr()`（跳过 `var()`）并沿 `revert_layer_fallback` 链
    /// 逐层回退直接或经 `attr()` 产出的 `revert-layer`，直到落到非 `revert-layer` 原始串或耗尽。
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
            let expanded = expand_attr_in_text_skip_var(&cur, self.facts)?;
            if parse_single_wide_keyword(&expanded) == Some(CssWideKeyword::RevertLayer) {
                let depth = theme_revert_depth.get(&id).copied().unwrap_or(0);
                if let Some(next_fb) = self.env.theme_vars.revert_layer_fallback(id, depth) {
                    cur = next_fb.to_owned();
                    theme_revert_depth.insert(id, depth + 1);
                    continue;
                }
            }
            return Some(expanded);
        }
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
        let mut queue: Vec<CustomPropId> =
            extract_active_referenced_custom_ids(raw, self.facts, &is_valid);
        while let Some(id) = queue.pop() {
            if !visited.insert(id) {
                continue;
            }
            if self.deferred_lh_rel.contains(&id)
                || (include_font_rel && self.deferred_font_rel.contains(&id))
            {
                return true;
            }
            if let Some((src, src_from_theme)) = self.winning_source_raw.get(&id) {
                let nexts = extract_active_referenced_custom_ids(src, self.facts, &is_valid);
                for target in nexts {
                    if *src_from_theme
                        && !self.facts.is_root()
                        && !self
                            .winning_source_raw
                            .get(&target)
                            .is_some_and(|(_, ft)| *ft)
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
        if !has_targets || !has_real_var_token(prop_raw) {
            return Ok(false);
        }
        let is_valid =
            |name: &str| matches!(self.lookup_custom_state(name), CustomLookup::Valid(_));
        let mut visited: BTreeSet<CustomPropId> = BTreeSet::new();
        let mut fwd_edges: BTreeMap<CustomPropId, Vec<CustomPropId>> = BTreeMap::new();
        let mut queue: Vec<CustomPropId> =
            extract_active_referenced_custom_ids(prop_raw, self.facts, &is_valid);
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
            if let Some((raw, src_from_theme)) = self.winning_source_raw.get(&id) {
                let nexts: Vec<CustomPropId> =
                    extract_active_referenced_custom_ids(raw, self.facts, &is_valid)
                        .into_iter()
                        .filter(|target| {
                            !(*src_from_theme && !self.facts.is_root())
                                || self
                                    .winning_source_raw
                                    .get(target)
                                    .is_some_and(|(_, ft)| *ft)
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
            let from_theme = self.winning_source_raw.get(&id).is_some_and(|(_, ft)| *ft);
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
                CustomPropValue::GuaranteedInvalid
            } else if from_theme {
                self.resolve_initial_value(id, def.as_ref())
            } else {
                self.resolve_unset_value(id, def.as_ref(), Some(calc), Some(color_ctx))
            };
            self.states.insert(id, SlotState::Done(fb));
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
        self.refresh_resolved_theme_if_needed(&roots, calc, color_ctx);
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
        self.refresh_resolved_theme_if_needed(&roots, calc, color_ctx);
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
        for (&id, (raw, id_from_theme)) in &self.winning_source_raw {
            if self.cycle_broken.contains(&id) || (!include_roots && roots.contains(&id)) {
                continue;
            }
            for target in extract_referenced_custom_ids(raw) {
                if *id_from_theme
                    && !self.facts.is_root()
                    && !self
                        .winning_source_raw
                        .get(&target)
                        .is_some_and(|(_, ft)| *ft)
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
            self.clear_deferred(id);
            if let Some(entry) = self.winners.get_mut(&id) {
                entry.2 = false;
            }
            let Some((raw, from_theme)) = self.winning_source_raw.get(&id).cloned() else {
                continue;
            };
            let def = self.prop_defs.get(&id).cloned();
            let Some(raw) = expand_attr_in_text_skip_var(&raw, self.facts) else {
                self.mark_pending_iacvt(id, from_theme, Some(calc), Some(color_ctx));
                continue;
            };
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
                self.finish_substituted_custom(
                    id,
                    &raw,
                    def.as_ref(),
                    Some(calc),
                    Some(color_ctx),
                    from_theme,
                )?;
            }
        }
        self.run_reduction_fixpoint(Some(calc), Some(color_ctx))
    }
}
