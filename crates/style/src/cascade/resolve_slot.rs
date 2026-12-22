//! 单个物理长手属性槽位的级联决胜、`var()`/`attr()` 替换、`revert`/`revert-layer` 与 IACVT 求值。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css::value::{CssColor, CssValue, CssWideKeyword};

use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, Inherited};
use super::decl_validate::is_valid_physical_longhand;
use super::facts::{Environment, Facts, ResolveError, StrictMissing};
use super::property::StandardProperty;
use super::resolve::PhysicalCandidate;
use super::resolve_apply::apply_standard_longhand;
use super::resolve_apply_eval::eval_font_size;
use super::resolve_attr::has_attr_tainted_url;
use super::resolve_custom::{
    CustomResolver, reparse_substituted_value, substitute_resolved_vars_checked,
    substitute_resolved_vars_for_font_size,
};
use super::resolve_format::{format_computed_property_default, format_computed_property_typed};
use super::resolve_reset::{copy_property_from_parent, reset_property_to_initial};
use super::resolve_var::reverts_utilities_layer;
use super::sheet::CascadeKey;
use super::shorthand::{ExpandedDecl, expand_shorthand_after_var, serialize_css_value_raw};
use super::types::CascadeDirection;
use super::value::{css_value_contains_attr, css_value_contains_var};
use super::written::{PropertyTrace, SlotEvalOutcome};
use super::{Importance, Origin};

/// 单个元素求值期间的待代换简写展开缓存（键含 `CustomResolver::revision`，跨 Pass 5 变更自动失效，
/// 避免 `all: var(--x)` 在每个物理槽位重复代换与展开）。
pub(super) type PendingShorthandCache = BTreeMap<
    (CascadeKey, StandardProperty, bool, u64),
    Option<BTreeMap<StandardProperty, CssValue>>,
>;

#[allow(clippy::too_many_arguments)]
pub(super) fn eval_physical_slot(
    prop: StandardProperty,
    cands: &[PhysicalCandidate],
    style: &mut ComputedStyle,
    custom: &CustomResolver<'_>,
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
    let mut matched: Vec<String> = if record_trace {
        let mut m: Vec<String> = cands.iter().filter_map(|c| c.label.clone()).collect();
        m.sort();
        m.dedup();
        m
    } else {
        Vec::new()
    };

    let mut active: Vec<usize> = (0..cands.len()).collect();
    active.sort_by_key(|&i| {
        (
            cands[i].key.origin_importance,
            !cands[i].from_legacy_utility,
            cands[i].key,
        )
    });

    let util_normal = Origin::Utilities.precedence(Importance::Normal);
    let mut chosen: Option<(usize, Option<CssValue>)> = None;
    let mut max_ll: Option<u32> = None;
    let mut rolled_back_kw: Option<CssWideKeyword> = None;
    let mut reverted_legacy = false;
    while let Some(idx) = active.pop() {
        let cand = &cands[idx];
        if max_ll.is_some_and(|lim| cand.logical_layer >= lim)
            || (cand.from_legacy_utility && reverted_legacy)
        {
            continue;
        }
        if let ExpandedDecl::Direct {
            value: CssValue::Wide(kw),
            ..
        } = &cand.expanded
        {
            match kw {
                CssWideKeyword::RevertLayer => {
                    if reverts_utilities_layer(cand.key.origin_importance) {
                        reverted_legacy = true;
                    }
                    rolled_back_kw = Some(CssWideKeyword::RevertLayer);
                    max_ll = Some(cand.logical_layer);
                    continue;
                }
                CssWideKeyword::Revert => {
                    // 四档 Origin 均属 Author 原点：revert 回滚整组 Author 候选至继承/初始值。
                    if cand.key.origin_importance >= util_normal {
                        reverted_legacy = true;
                    }
                    rolled_back_kw = Some(CssWideKeyword::Revert);
                    break;
                }
                _ => {
                    chosen = Some((idx, Some(CssValue::Wide(*kw))));
                    break;
                }
            }
        }
        let resolved: Option<CssValue> = match &cand.expanded {
            ExpandedDecl::Direct {
                value,
                raw_var_text,
                ..
            } => {
                if css_value_contains_var(value) || css_value_contains_attr(value) {
                    let raw = raw_var_text
                        .clone()
                        .unwrap_or_else(|| serialize_css_value_raw(value));
                    let strict_missing = StrictMissing::from_env(env);
                    let substituted = if prop == StandardProperty::FontSize {
                        substitute_resolved_vars_for_font_size(
                            &raw,
                            custom,
                            facts,
                            strict_missing,
                            0,
                        )?
                    } else {
                        substitute_resolved_vars_checked(&raw, custom, facts, strict_missing, 0)?
                    };
                    match substituted {
                        Some(sub)
                            if sub.tainted_spans.is_empty()
                                || !has_attr_tainted_url(&sub.text, &sub.tainted_spans) =>
                        {
                            reparse_substituted_value(prop.css_name(), &sub.text).filter(|v| {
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
                                        .check_substituted_property_value(prop, v, &sub.text)
                                        .is_ok()
                            })
                        }
                        _ => None,
                    }
                } else {
                    Some(value.clone())
                }
            }
            ExpandedDecl::PendingShorthand {
                shorthand,
                raw_text,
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
                            let entry = match substituted {
                                Some(sub)
                                    if sub.tainted_spans.is_empty()
                                        || !has_attr_tainted_url(&sub.text, &sub.tainted_spans) =>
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
                            };
                            vac.insert(entry)
                        }
                    };
                    entry_ref.as_ref().and_then(|map| map.get(&prop).cloned())
                }
            }
        };
        if let Some(CssValue::Wide(CssWideKeyword::RevertLayer)) = resolved {
            if reverts_utilities_layer(cand.key.origin_importance) {
                reverted_legacy = true;
            }
            rolled_back_kw = Some(CssWideKeyword::RevertLayer);
            max_ll = Some(cand.logical_layer);
            continue;
        }
        if let Some(CssValue::Wide(CssWideKeyword::Revert)) = resolved {
            if cand.key.origin_importance >= util_normal {
                reverted_legacy = true;
            }
            rolled_back_kw = Some(CssWideKeyword::Revert);
            break;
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
            reverted_legacy,
            reverted_legacy,
            false,
            false,
        ));
    };

    let winner = &cands[idx];
    let winner_utilities_or_above = winner.key.origin_importance >= util_normal || reverted_legacy;
    let winner_label = winner.label.clone();
    let mut iacvt = false;
    let mut read_parent_non_inherited = false;
    let mut copied_from_parent = false;

    let applied_wide_kw = match &resolved_css_val {
        Some(CssValue::Wide(
            kw @ (CssWideKeyword::Initial | CssWideKeyword::Inherit | CssWideKeyword::Unset),
        )) => Some(*kw),
        _ => None,
    };
    let mut applied_text: Option<String> = None;
    match resolved_css_val {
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
            applied_text = Some(format_computed_property_default(
                prop,
                style,
                exact_colors.get(&prop).copied(),
            ));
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
            applied_text = Some(format_computed_property_default(
                prop,
                style,
                exact_colors.get(&prop).copied(),
            ));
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
            applied_text = Some(format_computed_property_default(
                prop,
                style,
                exact_colors.get(&prop).copied(),
            ));
        }
        Some(val) => {
            if prop == StandardProperty::FontSize {
                if let Some((px, txt)) = eval_font_size(&val, calc_ctx) {
                    style.text.font_size = px;
                    applied_text = Some(txt);
                } else {
                    iacvt = true;
                }
            } else if let Some(outcome) = apply_standard_longhand(
                prop, &val, style, calc_ctx, color_ctx, facts, inherited, env,
            )? {
                if prop == StandardProperty::Color {
                    let is_direct_current_color = matches!(
                        val,
                        CssValue::Color(CssColor::CurrentColor(_))
                    ) || matches!(val, CssValue::Ident(ref s) if s.eq_ignore_ascii_case("currentcolor"));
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
                }
                applied_text = Some(outcome.css_text);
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
        applied_text = Some(format_computed_property_default(
            prop,
            style,
            exact_colors.get(&prop).copied(),
        ));
    }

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
    // 若胜出候选来自并存期旧 `StyleList` 投影，其计算值已落入 `style` 供同元素
    // `currentColor`/`em`/`lh` 与边框归零消费，但不标记为级联写入以免破坏非继承旧类语义。
    if cands[idx].from_legacy_utility {
        return Ok(SlotEvalOutcome::new(
            false,
            false,
            false,
            false,
            true,
            read_parent_non_inherited,
        ));
    }
    // `chosen` 为 `Some` 表示存在作者胜出候选；即使 IACVT 回退为 `unset` 也属于已写入属性，
    // 确保并存渲染桥用 `unset` 覆盖旧声明并向后代传播继承复位。
    Ok(SlotEvalOutcome::new(
        true,
        !cands[idx].from_default_sheet,
        winner_utilities_or_above,
        reverted_legacy,
        cands[idx].from_isolated_legacy_inline,
        read_parent_non_inherited,
    )
    .with_copied_from_parent(copied_from_parent))
}
