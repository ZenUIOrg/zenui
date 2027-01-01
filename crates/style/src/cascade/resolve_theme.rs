//! 纯主题层（`ThemeVars` + `@property`）记号流单步归约与 `attr()` 污点传播辅助。

use std::collections::BTreeMap;

use zenui_css_value_parse::lexer::{CssToken, tokenize};

use super::calc_eval::{CalcContext, computed_line_height_px};
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::CustomPropValue;
use super::facts::ResolveError;
use super::property::CustomPropId;
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_attr::{CustomAttrOutcome, eval_attr_in_custom_step};
use super::resolve_custom::{CustomLookup, CustomResolver, WinningSource};
use super::resolve_var::{
    TokenSafeWriter, find_matching_paren, has_real_var_or_attr_token, parse_single_wide_keyword,
    split_var_args,
};
use super::sheet::RegisteredProperty;
use super::types::MathF64;

pub(super) const DEFER_COLOR_SCHEME: u8 = 1 << 0;
pub(super) const DEFER_FONT_REL: u8 = 1 << 1;
pub(super) const DEFER_LH_REL: u8 = 1 << 2;

/// 纯主题层（`ThemeVars` + `@property`）一次性 O(V+E) 拓扑归约后的条目状态。
#[derive(Clone, Debug)]
pub(super) enum ThemeResolved {
    /// 主题层求值有效：保留供 O(1) 读取的静态值、仅在存在延迟依赖时保留的源文本、
    /// 精确 3 桶延迟掩码（`color-scheme` / `font-size` / `line-height`）、
    /// `text_scale != 1.0` 时的预去缩放字体轨道串，以及 `attr()` 污点标记。
    Valid {
        value: String,
        deferred_raw: Option<String>,
        deferred_flags: u8,
        font_size_unscaled: Option<String>,
        attr_tainted: bool,
    },
    /// 引用了未在主题与 `@property` 中定义的缺失令牌（记录根因名供 `strict_theme_tokens` 透传）。
    MissingTheme(String),
    /// 主题层成环、超深、超长或语法非法且无合法初始值。
    Invalid,
}

impl ThemeResolved {
    pub(super) fn byte_len(&self) -> usize {
        match self {
            Self::Valid {
                value,
                deferred_raw,
                font_size_unscaled,
                ..
            } => value
                .len()
                .saturating_add(deferred_raw.as_deref().map_or(0, str::len))
                .saturating_add(font_size_unscaled.as_deref().map_or(0, str::len)),
            Self::MissingTheme(m) => m.len(),
            Self::Invalid => 0,
        }
    }
}

pub(super) enum ThemeSlot {
    Pending {
        raw: String,
        deferred_raw: Option<String>,
        fs_raw: Option<String>,
        deferred_flags: u8,
        steps: usize,
        attr_tainted: bool,
    },
    Done(ThemeResolved),
}

impl ThemeSlot {
    pub(super) fn byte_len(&self) -> usize {
        match self {
            Self::Pending {
                raw,
                deferred_raw,
                fs_raw,
                ..
            } => raw
                .len()
                .saturating_add(deferred_raw.as_deref().map_or(0, str::len))
                .saturating_add(fs_raw.as_deref().map_or(0, str::len)),
            Self::Done(entry) => entry.byte_len(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeSubMode {
    Layout,
    Deferred,
    FontSize,
}

enum StreamOutcome {
    Done(String, u8, bool, bool),
    Pending(String, usize, u8, bool, bool),
    Failed(ThemeResolved),
    NoChange(Vec<CustomPropId>),
}

pub(super) enum ThemeStepOutcome {
    Next(ThemeSlot),
    NoChange(Vec<CustomPropId>),
}

pub(super) fn lookup_theme_slot_for_attr(
    var_name: &str,
    slots: &BTreeMap<CustomPropId, ThemeSlot>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    resolver: &CustomResolver<'_>,
) -> CustomLookup {
    let Some(cid) = CustomPropId::lookup_existing(var_name) else {
        return CustomLookup::Missing(var_name.to_owned());
    };
    match slots.get(&cid) {
        Some(ThemeSlot::Pending { .. }) => CustomLookup::Pending,
        Some(ThemeSlot::Done(ThemeResolved::Valid {
            value,
            attr_tainted,
            ..
        })) => CustomLookup::Valid {
            value: value.clone(),
            attr_tainted: *attr_tainted,
        },
        Some(ThemeSlot::Done(ThemeResolved::MissingTheme(m))) => CustomLookup::Missing(m.clone()),
        Some(ThemeSlot::Done(ThemeResolved::Invalid)) => CustomLookup::GuaranteedInvalid,
        None => {
            if let Some(d) = prop_defs.get(&cid) {
                match resolver.resolve_theme_initial_entry(d) {
                    ThemeResolved::Valid {
                        value,
                        attr_tainted,
                        ..
                    } => CustomLookup::Valid {
                        value,
                        attr_tainted,
                    },
                    _ => CustomLookup::GuaranteedInvalid,
                }
            } else {
                CustomLookup::Missing(var_name.to_owned())
            }
        }
    }
}

fn reduce_theme_stream(
    raw: &str,
    steps: usize,
    mode: ThemeSubMode,
    slots: &BTreeMap<CustomPropId, ThemeSlot>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    resolver: &CustomResolver<'_>,
) -> Result<StreamOutcome, ResolveError> {
    let Ok(tokens) = tokenize(raw) else {
        return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
    };
    let mut writer = TokenSafeWriter::with_capacity(raw.len());
    let mut changed = false;
    let mut saw_deferred: u8 = 0;
    let mut saw_fs_diff = false;
    let mut saw_tainted = false;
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
                return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(raw, inner) else {
                return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
            };
            let target_id = CustomPropId::lookup_existing(&var_name);
            let lookup = target_id.and_then(|cid| slots.get(&cid));
            match lookup {
                Some(ThemeSlot::Pending { .. }) => {
                    if let Some(cid) = target_id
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
                Some(ThemeSlot::Done(ThemeResolved::Valid {
                    value,
                    deferred_flags: dep_flags,
                    font_size_unscaled,
                    attr_tainted: dep_tainted,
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
                    if *dep_tainted {
                        saw_tainted = true;
                    }
                    if propagated_flags != 0 {
                        saw_deferred |= propagated_flags;
                        if mode == ThemeSubMode::Deferred {
                            let end_off =
                                tokens[close_idx].span.offset + tokens[close_idx].span.len;
                            writer.push_raw_tokens(&raw[tok.span.offset..end_off]);
                            prev_end = end_off;
                            i = close_idx + 1;
                            continue;
                        }
                    }
                    if font_size_unscaled.is_some() {
                        saw_fs_diff = true;
                    }
                    let next_step = steps.saturating_add(1);
                    if next_step > MAX_VAR_DEPTH {
                        return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
                    }
                    max_steps = max_steps.max(next_step);
                    let rep = if mode == ThemeSubMode::FontSize {
                        font_size_unscaled.as_deref().unwrap_or(value.as_str())
                    } else {
                        value.as_str()
                    };
                    writer.push_substituted(rep);
                    if writer.len() > MAX_VAR_EXPANDED_BYTES {
                        return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
                    }
                    changed = true;
                    prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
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
                            return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
                        }
                        max_steps = max_steps.max(next_step);
                        writer.push_substituted(&value);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
                        }
                        changed = true;
                        prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        i = close_idx + 1;
                        continue;
                    }
                    if let Some(fb_raw) = fb {
                        let next_step = steps.saturating_add(1);
                        if next_step > MAX_VAR_DEPTH {
                            return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
                        }
                        max_steps = max_steps.max(next_step);
                        writer.push_substituted(fb_raw);
                        if writer.len() > MAX_VAR_EXPANDED_BYTES {
                            return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
                        }
                        changed = true;
                        prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
                        i = close_idx + 1;
                        continue;
                    }
                    return Ok(StreamOutcome::Failed(match (lookup, reg_fallback) {
                        (Some(ThemeSlot::Done(ThemeResolved::MissingTheme(m))), _) => {
                            ThemeResolved::MissingTheme(m.clone())
                        }
                        (None, None) => ThemeResolved::MissingTheme(var_name),
                        _ => ThemeResolved::Invalid,
                    }));
                }
            }
        }
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
            };
            let inner = &tokens[i + 1..close_idx];
            let lookup_fn = |n: &str| lookup_theme_slot_for_attr(n, slots, prop_defs, resolver);
            let outcome = match eval_attr_in_custom_step(
                raw,
                inner,
                resolver.facts,
                &lookup_fn,
                super::facts::StrictMissing::DISABLED,
                true,
                resolver.is_full_cascade(),
                steps,
                &mut remaining_steps,
            ) {
                Ok(outcome) => outcome,
                Err(err @ ResolveError::UnsupportedRenderCapability { .. }) => return Err(err),
                Err(_) => return Ok(StreamOutcome::Failed(ThemeResolved::Invalid)),
            };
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
                    return Ok(StreamOutcome::Failed(ThemeResolved::MissingTheme(m)));
                }
                CustomAttrOutcome::Invalid => {
                    return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
                }
                CustomAttrOutcome::Resolved {
                    value,
                    attr_tainted,
                } => (value, attr_tainted),
            };
            let next_step = steps.saturating_add(1);
            if next_step > MAX_VAR_DEPTH {
                return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
            }
            max_steps = max_steps.max(next_step);
            saw_tainted |= attr_adds_taint;
            writer.push_substituted(&rep);
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Ok(StreamOutcome::Failed(ThemeResolved::Invalid));
            }
            changed = true;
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
    Ok(if changed {
        let next_raw = writer.into_string();
        if !has_real_var_or_attr_token(&next_raw) {
            StreamOutcome::Done(next_raw, saw_deferred, saw_fs_diff, saw_tainted)
        } else {
            StreamOutcome::Pending(next_raw, max_steps, saw_deferred, saw_fs_diff, saw_tainted)
        }
    } else if !has_real_var_or_attr_token(writer.as_str()) {
        StreamOutcome::Done(writer.into_string(), saw_deferred, saw_fs_diff, saw_tainted)
    } else {
        StreamOutcome::NoChange(blocking_deps)
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn reduce_theme_slot_once(
    raw: &str,
    deferred_raw: Option<&str>,
    fs_raw: Option<&str>,
    deferred_flags: u8,
    steps: usize,
    attr_tainted: bool,
    slots: &BTreeMap<CustomPropId, ThemeSlot>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    resolver: &CustomResolver<'_>,
) -> Result<ThemeStepOutcome, ResolveError> {
    let layout = reduce_theme_stream(raw, steps, ThemeSubMode::Layout, slots, prop_defs, resolver)?;
    let (next_raw, next_steps, done_layout, saw_def, saw_fs, saw_tainted) = match layout {
        StreamOutcome::Done(s, sd, sf, st) => (s, steps, true, sd, sf, st),
        StreamOutcome::Pending(s, ns, sd, sf, st) => (s, ns, false, sd, sf, st),
        StreamOutcome::Failed(err) => return Ok(ThemeStepOutcome::Next(ThemeSlot::Done(err))),
        StreamOutcome::NoChange(deps) => return Ok(ThemeStepOutcome::NoChange(deps)),
    };
    let next_dep_flags = deferred_flags | saw_def;
    let next_tainted = attr_tainted | saw_tainted;
    let next_deferred_raw = if next_dep_flags != 0 {
        let def_src = deferred_raw.unwrap_or(raw);
        let s = match reduce_theme_stream(
            def_src,
            steps,
            ThemeSubMode::Deferred,
            slots,
            prop_defs,
            resolver,
        )? {
            StreamOutcome::Done(s, _, _, _) | StreamOutcome::Pending(s, _, _, _, _) => s,
            StreamOutcome::NoChange(_) => def_src.to_owned(),
            StreamOutcome::Failed(_) => next_raw.clone(),
        };
        Some(s)
    } else {
        None
    };
    let next_fs_raw = if let Some(fs_src) = fs_raw {
        if saw_fs || fs_src != raw {
            Some(
                match reduce_theme_stream(
                    fs_src,
                    steps,
                    ThemeSubMode::FontSize,
                    slots,
                    prop_defs,
                    resolver,
                )? {
                    StreamOutcome::Done(s, _, _, _) | StreamOutcome::Pending(s, _, _, _, _) => s,
                    StreamOutcome::NoChange(_) => fs_src.to_owned(),
                    StreamOutcome::Failed(_) => next_raw.clone(),
                },
            )
        } else {
            Some(next_raw.clone())
        }
    } else {
        None
    };
    Ok(if done_layout {
        ThemeStepOutcome::Next(ThemeSlot::Done(ThemeResolved::Valid {
            value: next_raw,
            deferred_raw: next_deferred_raw,
            deferred_flags: next_dep_flags,
            font_size_unscaled: next_fs_raw,
            attr_tainted: next_tainted,
        }))
    } else {
        ThemeStepOutcome::Next(ThemeSlot::Pending {
            raw: next_raw,
            deferred_raw: next_deferred_raw,
            fs_raw: next_fs_raw,
            deferred_flags: next_dep_flags,
            steps: next_steps,
            attr_tainted: next_tainted,
        })
    })
}

impl CustomResolver<'_> {
    /// 显式 `inherit` 时优先从直接父级已注册 `@property` 槽位继承值与完整伴随元信息
    /// （优先读取 `parent_style`，缺省时回退 `inherited.parent_slots` 与 `parent_slot_meta`）。
    pub(super) fn try_inherit_parent_slot(&mut self, id: CustomPropId) -> Option<CustomPropValue> {
        let from_parent_style = self
            .parent_style
            .and_then(|p| p.slots.as_ref())
            .and_then(|slots| slots.values.get(&id));
        let slot_val = from_parent_style.or_else(|| {
            self.inherited
                .parent_slots
                .as_ref()
                .and_then(|slots| slots.values.get(&id))
        })?;
        let val = slot_val.clone();
        let use_parent_style = from_parent_style.is_some();
        self.sync_inherited_font_size_unscaled(id, true);
        let parent_tainted = if use_parent_style {
            self.parent_style
                .and_then(|p| p.cssom())
                .and_then(|c| c.attr_tainted_custom.as_ref())
                .is_some_and(|set| set.contains(&id))
        } else {
            self.inherited
                .parent_slot_meta()
                .and_then(|meta| meta.attr_tainted_custom.as_ref())
                .is_some_and(|set| set.contains(&id))
        };
        self.set_attr_tainted(id, parent_tainted);
        let cause = if use_parent_style {
            self.parent_style
                .and_then(|p| p.cssom())
                .and_then(|c| c.missing_theme_causes.as_ref())
                .and_then(|m| m.get(&id))
                .cloned()
        } else {
            self.inherited
                .parent_slot_meta()
                .and_then(|meta| meta.missing_theme_causes.as_ref())
                .and_then(|m| m.get(&id))
                .cloned()
        };
        if let Some(cause) = cause {
            self.missing_theme_causes.insert(id, cause);
        } else {
            self.missing_theme_causes.remove(&id);
        }
        Some(val)
    }

    /// 非根元素无祖先覆盖时从虚拟根 `@layer theme`（`env.theme_vars` 优先于 `sheet_theme_defaults`）回退。
    pub(super) fn try_resolve_virtual_theme_inherit(
        &mut self,
        id: CustomPropId,
        def: Option<&RegisteredProperty>,
        explicit_inherit: bool,
        override_calc: Option<&CalcContext>,
        override_color: Option<&ColorEvalCtx>,
    ) -> Result<Option<CustomPropValue>, ResolveError> {
        let use_env_theme = !self.inherited.from_parent && self.env.theme_vars.get(id).is_some();
        let can_inherit_virtual_root_sheet =
            def.is_none_or(|d| d.inherits) || (explicit_inherit && !self.inherited.from_parent);
        let sheet_raw = if !use_env_theme
            && self.env.theme_vars.get(id).is_none()
            && can_inherit_virtual_root_sheet
        {
            self.sheet_theme_defaults.get(&id).copied()
        } else {
            None
        };
        if !use_env_theme && sheet_raw.is_none() {
            return Ok(None);
        }
        if let Some(raw) = sheet_raw {
            if !self.winner_layers.contains_key(&id) {
                self.sheet_default_only.insert(id);
            }
            if !self.theme_cycle_broken.contains(&id)
                && !has_real_var_or_attr_token(raw)
                && parse_single_wide_keyword(raw).is_none()
                && zenui_css_value_parse::value::validate_declaration_value_str(raw, false, true)
                    .is_ok()
            {
                self.missing_theme_causes.remove(&id);
                self.clear_deferred(id);
                let (val, failed) = self.finalize_raw_value(
                    id,
                    raw,
                    def,
                    override_calc,
                    override_color,
                    true,
                    false,
                )?;
                if failed && !self.winner_layers.contains_key(&id) {
                    self.set_winner_trace(id, None, true);
                }
                if !failed
                    && (self.deferred_color_scheme.contains(&id)
                        || self.deferred_font_rel.contains(&id)
                        || self.deferred_lh_rel.contains(&id))
                {
                    self.winning_source_raw.insert(
                        id,
                        WinningSource {
                            raw: raw.to_owned(),
                            from_theme: true,
                            base_attr_tainted: false,
                        },
                    );
                }
                return Ok(Some(val));
            }
        }
        self.resolve_theme_var_fallback(id, def, override_calc, override_color)
            .map(Some)
    }

    pub(super) fn default_typed_calc(&self) -> CalcContext {
        let root_fs = self.inherited.root_font_size_px.map_or_else(
            || self.env.scaled_root_font_size().to_f64_px(),
            MathF64::to_f64,
        );
        let (outer_cq_w, outer_cq_h) =
            super::matcher_conditions::resolve_container_unit_basis_opt(self.facts, self.inherited);
        let cq_w = outer_cq_w.map_or(
            self.env.viewport_width.to_f64_px(),
            super::types::FixedPx::to_f64_px,
        );
        let cq_h = outer_cq_h.map_or(
            self.env.viewport_height.to_f64_px(),
            super::types::FixedPx::to_f64_px,
        );
        CalcContext {
            root_font_size_px: root_fs,
            elem_font_size_px: self.inherited.font_size.to_f64_px(),
            root_line_height_px: self
                .inherited
                .root_line_height_px
                .map_or(root_fs * 1.2, MathF64::to_f64),
            elem_line_height_px: computed_line_height_px(
                self.inherited.line_height,
                self.inherited.line_height_exact(),
                self.inherited.font_size.to_f64_px(),
            ),
            viewport_width_px: self.env.viewport_width.to_f64_px(),
            viewport_height_px: self.env.viewport_height.to_f64_px(),
            container_width_px: Some(cq_w),
            container_height_px: Some(cq_h),
            cq_w_is_viewport_fallback: outer_cq_w.is_none(),
            cq_h_is_viewport_fallback: outer_cq_h.is_none(),
            track_viewport_use: true,
            text_scale: self.env.text_scale.to_f64(),
            scale_absolute_lengths: false,
            percent_basis_px: None,
        }
    }

    pub(super) fn default_typed_color(&self, calc: CalcContext) -> ColorEvalCtx {
        let used_color_scheme = super::resolve_reset::compute_used_color_scheme(
            self.inherited.color_scheme.as_deref(),
            self.env.color_scheme,
        );
        ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(self.inherited.color),
            system_colors: super::resolve_reset::effective_system_colors(
                self.env,
                used_color_scheme,
            ),
            used_color_scheme,
            calc,
        }
    }
}
