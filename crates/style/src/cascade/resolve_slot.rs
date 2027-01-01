//! 单个物理长手属性槽位的级联决胜、`var()`/`attr()` 替换、`revert`/`revert-layer` 与 IACVT 求值。

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(any(test, feature = "cssom-trace"))]
use std::sync::Arc;

use zenui_css_ir::value::{CssColor, CssValue, CssWideKeyword};

use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, Inherited};
use super::decl_validate::is_valid_physical_longhand;
use super::facts::{Environment, Facts, ResolveError, StrictMissing};
use super::property::StandardProperty;
use super::resolve::PhysicalCandidate;
use super::resolve_apply::apply_standard_longhand;
use super::resolve_apply_eval::eval_font_size_opt_text;
#[cfg(feature = "runtime-css")]
use super::resolve_attr::has_attr_tainted_url;
#[cfg(feature = "runtime-css")]
use super::resolve_custom::{
    CustomResolver, reparse_substituted_value, substitute_resolved_vars_checked,
    substitute_resolved_vars_for_font_size,
};
#[cfg(any(test, feature = "cssom-trace"))]
use super::resolve_format::{format_computed_property_default, format_computed_property_typed};
use super::resolve_reset::{copy_property_from_parent, reset_property_to_initial};
#[cfg(not(feature = "runtime-css"))]
use super::resolve_var_static::StaticCustomResolver;
use super::sheet::CascadeKey;
#[cfg(feature = "runtime-css")]
use super::shorthand::expand_shorthand_after_var;
#[cfg(not(feature = "runtime-css"))]
use super::shorthand::expand_shorthand_after_var_ast;
use super::shorthand::{ExpandedDecl, serialize_css_value_raw};
use super::types::CascadeDirection;
use super::value::{css_value_contains_attr, css_value_contains_var};
use super::written::{PropertyTrace, SlotEvalOutcome};

/// 单个元素求值期间的待代换简写展开缓存（键含 `CustomResolver::revision`，跨 Pass 5 变更自动失效，
/// 避免 `all: var(--x)` 在每个物理槽位重复代换与展开）。
pub(super) type PendingShorthandCache = BTreeMap<
    (CascadeKey, StandardProperty, bool, u64),
    Option<BTreeMap<StandardProperty, CssValue>>,
>;

#[cfg(feature = "runtime-css")]
type ActiveCustomResolver<'a> = CustomResolver<'a>;
#[cfg(not(feature = "runtime-css"))]
type ActiveCustomResolver<'a> = StaticCustomResolver<'a>;

#[allow(clippy::too_many_arguments)]
pub(super) fn eval_physical_slot(
    prop: StandardProperty,
    cands: &[PhysicalCandidate],
    style: &mut ComputedStyle,
    custom: &ActiveCustomResolver<'_>,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
    dir: CascadeDirection,
    cyclic_shorthand_keys: &BTreeSet<CascadeKey>,
    pending_shorthand_cache: &mut PendingShorthandCache,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    current_color_props: &mut BTreeSet<StandardProperty>,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) -> Result<SlotEvalOutcome, ResolveError> {
    #[cfg(not(any(test, feature = "cssom-trace")))]
    let record_trace = {
        let _ = (record_trace, traces);
        false
    };
    let mut matched: Vec<String> = if record_trace {
        let mut m: Vec<String> = cands.iter().filter_map(|c| c.label.clone()).collect();
        m.sort();
        m.dedup();
        m
    } else {
        Vec::new()
    };

    enum CandPopper {
        Single(Option<usize>),
        Sorted(Vec<usize>),
    }
    impl CandPopper {
        #[inline]
        fn pop(&mut self) -> Option<usize> {
            match self {
                Self::Single(idx) => idx.take(),
                Self::Sorted(v) => v.pop(),
            }
        }
    }
    let mut active = match cands.len() {
        0 => CandPopper::Single(None),
        1 => CandPopper::Single(Some(0)),
        _ => CandPopper::Sorted(super::sort_util::sorted_indices_by_cascade_key(
            cands,
            |c| c.key,
        )),
    };

    let mut chosen: Option<(usize, Option<Cow<'_, CssValue>>)> = None;
    let mut max_ll: Option<u32> = None;
    let mut rolled_back_kw: Option<CssWideKeyword> = None;
    while let Some(idx) = active.pop() {
        let cand = &cands[idx];
        if max_ll.is_some_and(|lim| cand.logical_layer >= lim) {
            continue;
        }
        if let ExpandedDecl::Direct { value, .. } = &cand.expanded
            && let CssValue::Wide(kw) = value.as_ref()
        {
            match kw {
                CssWideKeyword::RevertLayer => {
                    rolled_back_kw = Some(CssWideKeyword::RevertLayer);
                    max_ll = Some(cand.logical_layer);
                    continue;
                }
                CssWideKeyword::Revert => {
                    // 四档 Origin 均属 Author 原点：revert 回滚整组 Author 候选至继承/初始值。
                    rolled_back_kw = Some(CssWideKeyword::Revert);
                    break;
                }
                _ => {
                    chosen = Some((idx, Some(Cow::Borrowed(value.as_ref()))));
                    break;
                }
            }
        }
        let resolved: Option<Cow<'_, CssValue>> = match &cand.expanded {
            ExpandedDecl::Direct {
                value,
                raw_var_text,
                direct_var_id,
                has_var_or_attr,
                ..
            } => {
                if *has_var_or_attr {
                    #[cfg(feature = "runtime-css")]
                    {
                        if let Some(var_id) = *direct_var_id
                            && let Some((theme_raw, parsed_opt)) = custom
                                .lookup_direct_theme_var(var_id, prop == StandardProperty::FontSize)
                        {
                            parsed_opt
                                .filter(|v| {
                                    !prop.is_rejected_in_full_cascade()
                                        && (matches!(v, CssValue::Wide(_))
                                            || (!css_value_contains_var(v)
                                                && !css_value_contains_attr(v)
                                                && is_valid_physical_longhand(
                                                    prop,
                                                    v,
                                                    Some(theme_raw),
                                                )))
                                        && env
                                            .capability
                                            .check_substituted_property_value(prop, v, theme_raw)
                                            .is_ok()
                                })
                                .map(Cow::Borrowed)
                        } else if let CssValue::Var {
                            name,
                            fallback: Some(fb),
                            fallback_raw: Some(fb_raw),
                        } = value.as_ref()
                            && !matches!(fb.as_ref(), CssValue::RawTokens(_) | CssValue::Empty)
                            && !fb_raw.contains('!')
                            && !css_value_contains_var(fb.as_ref())
                            && !css_value_contains_attr(fb.as_ref())
                            && custom
                                .is_var_missing_or_invalid(name, prop == StandardProperty::FontSize)
                        {
                            let fb_ref = fb.as_ref();
                            let fb_valid = !prop.is_rejected_in_full_cascade()
                                && (matches!(fb_ref, CssValue::Wide(_))
                                    || is_valid_physical_longhand(
                                        prop,
                                        fb_ref,
                                        Some(fb_raw.as_str()),
                                    ))
                                && env
                                    .capability
                                    .check_substituted_property_value(prop, fb_ref, fb_raw.as_str())
                                    .is_ok();
                            fb_valid.then_some(Cow::Borrowed(fb_ref))
                        } else {
                            let raw_owned;
                            let raw = match raw_var_text.as_deref() {
                                Some(r) => r,
                                None => {
                                    raw_owned = serialize_css_value_raw(value.as_ref());
                                    raw_owned.as_str()
                                }
                            };
                            let strict_missing = StrictMissing::from_env(env);
                            let substituted = if prop == StandardProperty::FontSize {
                                substitute_resolved_vars_for_font_size(
                                    raw,
                                    custom,
                                    facts,
                                    strict_missing,
                                    0,
                                )?
                            } else {
                                substitute_resolved_vars_checked(
                                    raw,
                                    custom,
                                    facts,
                                    strict_missing,
                                    0,
                                )?
                            };
                            match substituted {
                                Some(sub)
                                    if sub.tainted_spans.is_empty()
                                        || !has_attr_tainted_url(&sub.text, &sub.tainted_spans) =>
                                {
                                    reparse_substituted_value(prop.css_name(), &sub.text)
                                        .filter(|v| {
                                            !prop.is_rejected_in_full_cascade()
                                                && (matches!(v, CssValue::Wide(_))
                                                    || (!css_value_contains_var(v)
                                                        && !css_value_contains_attr(v)
                                                        && is_valid_physical_longhand(
                                                            prop,
                                                            v,
                                                            Some(&sub.text),
                                                        )))
                                                && env
                                                    .capability
                                                    .check_substituted_property_value(
                                                        prop, v, &sub.text,
                                                    )
                                                    .is_ok()
                                        })
                                        .map(Cow::Owned)
                                }
                                _ => None,
                            }
                        }
                    }
                    #[cfg(not(feature = "runtime-css"))]
                    {
                        let _ = raw_var_text;
                        let check_static_val = |v: &CssValue, raw_opt: Option<&str>| -> bool {
                            let raw_owned;
                            let raw = match raw_opt {
                                Some(r) => r,
                                None => {
                                    raw_owned = serialize_css_value_raw(v);
                                    raw_owned.as_str()
                                }
                            };
                            !prop.is_rejected_in_full_cascade()
                                && (matches!(v, CssValue::Wide(_))
                                    || (!css_value_contains_var(v)
                                        && !css_value_contains_attr(v)
                                        && is_valid_physical_longhand(prop, v, Some(raw))))
                                && env
                                    .capability
                                    .check_substituted_property_value(prop, v, raw)
                                    .is_ok()
                        };
                        if let Some(var_id) = *direct_var_id
                            && let Some((theme_raw, theme_val)) =
                                custom.lookup_direct_theme_var(var_id)
                        {
                            check_static_val(theme_val, Some(theme_raw))
                                .then_some(Cow::Borrowed(theme_val))
                        } else if let CssValue::Var {
                            name,
                            fallback: Some(fb),
                            fallback_raw,
                        } = value.as_ref()
                            && !matches!(fb.as_ref(), CssValue::RawTokens(_) | CssValue::Empty)
                            && !css_value_contains_var(fb.as_ref())
                            && !css_value_contains_attr(fb.as_ref())
                            && custom.is_var_missing_or_invalid(name)
                        {
                            let fb_ref = fb.as_ref();
                            check_static_val(fb_ref, fallback_raw.as_deref())
                                .then_some(Cow::Borrowed(fb_ref))
                        } else {
                            let strict_missing = StrictMissing::from_env(env);
                            custom
                                .substitute_standard_value(value.as_ref(), strict_missing)?
                                .filter(|(v, raw)| check_static_val(v, raw.as_deref()))
                                .map(|(v, _)| Cow::Owned(v))
                        }
                    }
                } else {
                    Some(Cow::Borrowed(value.as_ref()))
                }
            }
            ExpandedDecl::PendingShorthand {
                shorthand,
                raw_text,
                #[cfg(any(not(feature = "runtime-css"), test))]
                value,
                ..
            } => {
                if cyclic_shorthand_keys.contains(&cand.key) {
                    None
                } else {
                    let is_font_size = prop == StandardProperty::FontSize;
                    let cache_key = (cand.key, *shorthand, is_font_size, custom.revision());
                    let entry_ref = match pending_shorthand_cache.entry(cache_key) {
                        std::collections::btree_map::Entry::Occupied(occ) => occ.into_mut(),
                        std::collections::btree_map::Entry::Vacant(vac) => {
                            let strict_missing = StrictMissing::from_env(env);
                            #[cfg(feature = "runtime-css")]
                            let entry = {
                                #[cfg(test)]
                                let _ = value;
                                let substituted = if is_font_size {
                                    substitute_resolved_vars_for_font_size(
                                        raw_text,
                                        custom,
                                        facts,
                                        strict_missing,
                                        0,
                                    )?
                                } else {
                                    substitute_resolved_vars_checked(
                                        raw_text,
                                        custom,
                                        facts,
                                        strict_missing,
                                        0,
                                    )?
                                };
                                match substituted {
                                    Some(sub)
                                        if sub.tainted_spans.is_empty()
                                            || !has_attr_tainted_url(
                                                &sub.text,
                                                &sub.tainted_spans,
                                            ) =>
                                    {
                                        expand_shorthand_after_var(
                                            *shorthand,
                                            &sub.text,
                                            dir,
                                            env.capability,
                                        )
                                        .map(|pairs| pairs.into_iter().collect::<BTreeMap<_, _>>())
                                    }
                                    _ => None,
                                }
                            };
                            #[cfg(not(feature = "runtime-css"))]
                            let entry = {
                                let _ = raw_text;
                                custom
                                    .substitute_standard_value(value.as_ref(), strict_missing)?
                                    .and_then(|(sub, sub_raw)| {
                                        expand_shorthand_after_var_ast(
                                            *shorthand,
                                            sub,
                                            sub_raw.as_deref(),
                                            dir,
                                            env.capability,
                                        )
                                    })
                                    .map(|pairs| pairs.into_iter().collect::<BTreeMap<_, _>>())
                            };
                            vac.insert(entry)
                        }
                    };
                    entry_ref
                        .as_ref()
                        .and_then(|map| map.get(&prop).cloned().map(Cow::Owned))
                }
            }
        };
        if let Some(val) = resolved.as_deref() {
            if matches!(val, CssValue::Wide(CssWideKeyword::RevertLayer)) {
                rolled_back_kw = Some(CssWideKeyword::RevertLayer);
                max_ll = Some(cand.logical_layer);
                continue;
            }
            if matches!(val, CssValue::Wide(CssWideKeyword::Revert)) {
                rolled_back_kw = Some(CssWideKeyword::Revert);
                break;
            }
        }
        chosen = Some((idx, resolved));
        break;
    }

    let is_current = env.capability.profile() == super::capability::CapabilityProfile::Current;
    let Some((idx, resolved_css_val)) = chosen else {
        if is_current && let Some(kw) = rolled_back_kw {
            super::capability_resolve::check_resolved_s01_wide_outcome(
                prop,
                style,
                inherited,
                parent_style,
                kw,
            )?;
        }
        #[cfg(any(test, feature = "cssom-trace"))]
        if record_trace && !matched.is_empty() {
            let txt =
                format_computed_property_default(prop, style, exact_colors.get(&prop).copied());
            traces.insert(
                prop.css_name().to_owned(),
                PropertyTrace {
                    value: txt,
                    winner: None,
                    matched,
                    invalid_at_computed_value_time: false,
                },
            );
        }
        let rolled_back_default =
            rolled_back_kw.is_some() && cands.iter().any(|c| c.from_default_sheet);
        return Ok(SlotEvalOutcome::new(
            rolled_back_default,
            rolled_back_default,
            false,
        ));
    };

    let winner = &cands[idx];
    let winner_label = if record_trace {
        winner.label.clone()
    } else {
        None
    };
    let mut iacvt = false;
    let mut read_parent_non_inherited = false;
    let mut copied_from_parent = false;

    let applied_wide_kw = match resolved_css_val.as_deref() {
        Some(CssValue::Wide(
            kw @ (CssWideKeyword::Initial | CssWideKeyword::Inherit | CssWideKeyword::Unset),
        )) => Some(*kw),
        _ => None,
    };
    let mut applied_text: Option<String> = None;
    match resolved_css_val.as_deref() {
        Some(CssValue::Wide(CssWideKeyword::Initial)) => {
            reset_property_to_initial(
                prop,
                style,
                inherited,
                env,
                color_ctx.current_color,
                color_ctx.system_colors,
                exact_colors,
                current_color_props,
            );
            #[cfg(any(test, feature = "cssom-trace"))]
            if record_trace {
                applied_text = Some(format_computed_property_default(
                    prop,
                    style,
                    exact_colors.get(&prop).copied(),
                ));
            }
        }
        Some(CssValue::Wide(CssWideKeyword::Inherit)) => {
            if !prop.is_inherited() {
                read_parent_non_inherited = true;
            }
            copied_from_parent = true;
            copy_property_from_parent(
                prop,
                style,
                inherited,
                parent_style,
                calc_ctx,
                color_ctx,
                facts,
                env,
                exact_colors,
                current_color_props,
            );
            #[cfg(any(test, feature = "cssom-trace"))]
            if record_trace {
                applied_text = Some(format_computed_property_default(
                    prop,
                    style,
                    exact_colors.get(&prop).copied(),
                ));
            }
        }
        Some(CssValue::Wide(CssWideKeyword::Unset)) => {
            if prop.is_inherited() {
                copied_from_parent = true;
                copy_property_from_parent(
                    prop,
                    style,
                    inherited,
                    parent_style,
                    calc_ctx,
                    color_ctx,
                    facts,
                    env,
                    exact_colors,
                    current_color_props,
                );
            } else {
                reset_property_to_initial(
                    prop,
                    style,
                    inherited,
                    env,
                    color_ctx.current_color,
                    color_ctx.system_colors,
                    exact_colors,
                    current_color_props,
                );
            }
            #[cfg(any(test, feature = "cssom-trace"))]
            if record_trace {
                applied_text = Some(format_computed_property_default(
                    prop,
                    style,
                    exact_colors.get(&prop).copied(),
                ));
            }
        }
        Some(val) => {
            #[cfg(any(test, feature = "cssom-trace"))]
            let need_text = !is_current || record_trace;
            #[cfg(not(any(test, feature = "cssom-trace")))]
            let need_text = false;
            if prop == StandardProperty::FontSize {
                if let Some((px, txt)) = eval_font_size_opt_text(val, calc_ctx, need_text) {
                    style.text.font_size = px;
                    if record_trace {
                        applied_text = Some(txt.into_owned());
                    }
                } else {
                    iacvt = true;
                }
            } else if let Some(outcome) = apply_standard_longhand(
                prop, val, style, calc_ctx, color_ctx, facts, inherited, env, need_text,
            )? {
                if prop == StandardProperty::Color {
                    let is_direct_current_color = matches!(
                        val,
                        CssValue::Color(CssColor::CurrentColor(_))
                    ) || matches!(val, CssValue::Ident(s) if s.eq_ignore_ascii_case("currentcolor"));
                    if is_direct_current_color {
                        copied_from_parent = true;
                        current_color_props.insert(prop);
                    } else {
                        current_color_props.remove(&prop);
                    }
                } else if let Some(tmpl) = outcome.current_color_template {
                    if tmpl.is_direct_current_color() {
                        current_color_props.insert(prop);
                    } else {
                        current_color_props.remove(&prop);
                    }
                    style.set_current_color_expr(prop, tmpl);
                } else {
                    current_color_props.remove(&prop);
                    style.clear_current_color_expr(prop);
                }
                if let Some(c) = outcome.color {
                    exact_colors.insert(prop, c);
                    if prop != StandardProperty::Color {
                        if let Some(sys) = c.system_kind() {
                            style.set_system_color_prop(prop, sys);
                        } else {
                            style.clear_system_color_prop(prop);
                        }
                    }
                } else if prop != StandardProperty::Color {
                    style.clear_system_color_prop(prop);
                }
                if !matches!(prop, StandardProperty::Color | StandardProperty::LineHeight) {
                    #[cfg(any(test, feature = "cssom-trace"))]
                    if !is_current {
                        let typed_text = format_computed_property_typed(prop, style, None);
                        if outcome.css_text != typed_text {
                            style.set_text_override(prop, Arc::from(outcome.css_text.as_str()));
                        } else {
                            style.clear_text_override(prop);
                        }
                    } else if style.computed_text_overrides().is_some() {
                        style.clear_text_override(prop);
                    }
                    #[cfg(not(any(test, feature = "cssom-trace")))]
                    if style.computed_text_overrides().is_some() {
                        style.clear_text_override(prop);
                    }
                }
                if record_trace {
                    applied_text = Some(outcome.css_text);
                }
            } else {
                iacvt = true;
            }
        }
        None => {
            iacvt = true;
        }
    }

    if !iacvt
        && is_current
        && let Some(kw) = applied_wide_kw
    {
        super::capability_resolve::check_resolved_s01_wide_outcome(
            prop,
            style,
            inherited,
            parent_style,
            kw,
        )?;
    }

    if iacvt {
        // CSS Custom Properties Level 1: IACVT 等价于 `unset`（不落回低优先级规则）。
        if prop.is_inherited() {
            copied_from_parent = true;
            copy_property_from_parent(
                prop,
                style,
                inherited,
                parent_style,
                calc_ctx,
                color_ctx,
                facts,
                env,
                exact_colors,
                current_color_props,
            );
        } else {
            reset_property_to_initial(
                prop,
                style,
                inherited,
                env,
                color_ctx.current_color,
                color_ctx.system_colors,
                exact_colors,
                current_color_props,
            );
        }
        #[cfg(any(test, feature = "cssom-trace"))]
        if record_trace {
            applied_text = Some(format_computed_property_default(
                prop,
                style,
                exact_colors.get(&prop).copied(),
            ));
        }
    }

    #[cfg(any(test, feature = "cssom-trace"))]
    if record_trace {
        let value = applied_text.unwrap_or_else(|| {
            format_computed_property_default(prop, style, exact_colors.get(&prop).copied())
        });
        let _ = &mut matched;
        traces.insert(
            prop.css_name().to_owned(),
            PropertyTrace {
                value,
                winner: winner_label,
                matched,
                invalid_at_computed_value_time: iacvt,
            },
        );
    }
    #[cfg(not(any(test, feature = "cssom-trace")))]
    let _ = (&applied_text, &winner_label, &mut matched, iacvt);
    Ok(SlotEvalOutcome::new(
        true,
        !cands[idx].from_default_sheet,
        read_parent_non_inherited,
    )
    .with_copied_from_parent(copied_from_parent))
}
