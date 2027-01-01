//! 纯静态自定义属性求值器的只读查询、标准/关键帧代换、`direction` 求值与 `ComputedStyle` 提交。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css_ir::value::{CssValue, CssWideKeyword};

#[cfg(not(feature = "runtime-css"))]
use super::capability::CapabilityProfile;
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited, RegisteredProps};
use super::facts::{Environment, Facts, ResolveError, StrictMissing};
use super::matcher::resolve_facts_direction_hint;
use super::property::{CustomPropId, StandardProperty};
use super::resolve::{MAX_SUBST_STEPS, RawCandidate};
use super::resolve_var_static::{StaticCustomResolver, StaticSlot};
use super::resolve_var_static_eval::{
    StaticSubstCtx, StaticVarLookup, SubstOutcome, css_value_contains_url_fn,
};
use super::shorthand::serialize_css_value_raw;
use super::static_value_parse::parse_static_css_value;
use super::theme_palette::{ThemeVarMask, theme_var_slot_from_name};
use super::types::CascadeDirection;
use super::value::Value;
use super::written::PropertyTrace;

impl<'a> StaticCustomResolver<'a> {
    #[inline]
    fn inherited_is_pure_theme(&self) -> bool {
        self.inherited.attr_tainted_custom().is_none()
            && self.inherited.missing_theme_causes().is_none()
            && self
                .inherited
                .custom_props
                .as_ref()
                .zip(self.env.theme_vars.root_custom_props())
                .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }

    /// 零分配快路径：单层 `var(--token)` 直达未覆写的内置主题变量，直接借用预归约 `(&str, &CssValue)`。
    #[inline]
    pub(crate) fn lookup_direct_theme_var(
        &self,
        id: CustomPropId,
    ) -> Option<(&'a str, &'a CssValue)> {
        let pure_theme_hit = if self.fast_root_theme_only
            || (self.fast_inherited_only && self.inherited_is_pure_theme())
            || (self.delta_base.is_some()
                && !self.slots.contains_key(&id)
                && (!self.delta_from_inherited || self.inherited_is_pure_theme()))
        {
            true
        } else if self.inherited.from_parent
            && self.inherited.attr_tainted_custom().is_none()
            && self.inherited.missing_theme_causes().is_none()
            && let Some(tid) = self.env.theme_vars.theme_cache_id()
            && self.inherited.inherited_theme_id.0 == tid
            && !self.slots.contains_key(&id)
            && !self.raw_custom.contains_key(&id)
            && !self.prop_defs.contains_key(&id)
            && !self.sheet_theme_defaults.contains_key(&id)
            && !self.ephemeral_custom_props.contains_key(&id)
            && let Some(slot) = theme_var_slot_from_name(id.as_str())
        {
            !self.inherited.overridden_theme_vars.contains(slot)
        } else {
            false
        };
        if !pure_theme_hit {
            return None;
        }
        let entry = self.env.theme_vars.typed_entry(id)?;
        entry.reduced_pair()
    }

    /// 零分配判断变量在当前作用域是否缺失或 guaranteed-invalid。
    #[inline]
    pub(crate) fn is_var_missing_or_invalid(&self, name: &str) -> bool {
        let Some(id) = CustomPropId::lookup_existing(name) else {
            return true;
        };
        if self.fast_root_theme_only {
            return self.env.theme_vars.get(id).is_none();
        }
        if self.fast_inherited_only {
            if let Some(missing) = self
                .inherited
                .missing_theme_causes()
                .and_then(|m| m.get(&id))
                && self.env.is_strict_missing_var(missing)
            {
                return true;
            }
            return !matches!(
                self.inherited
                    .custom_props
                    .as_ref()
                    .and_then(|c| c.values.get(&id)),
                Some(CustomPropValue::Valid(_))
            );
        }
        if let Some(missing) = self.missing_theme_causes.get(&id)
            && self.env.is_strict_missing_var(missing)
        {
            return true;
        }
        match self.slots.get(&id) {
            Some(StaticSlot::Valid { .. }) => false,
            Some(_) => true,
            None => {
                if self.delta_from_inherited
                    && let Some(missing) = self
                        .inherited
                        .missing_theme_causes()
                        .and_then(|m| m.get(&id))
                    && self.env.is_strict_missing_var(missing)
                {
                    return true;
                }
                !matches!(
                    self.delta_base.and_then(|b| b.values.get(&id)),
                    Some(CustomPropValue::Valid(_))
                )
            }
        }
    }

    fn lookup_var_readonly(&self, name: &str) -> StaticVarLookup {
        let Some(id) = CustomPropId::lookup_existing(name) else {
            return StaticVarLookup::Missing(name.to_owned());
        };
        if self.fast_root_theme_only {
            if let Some(entry) = self.env.theme_vars.typed_entry(id)
                && let Some((r_raw, r_val)) = entry.reduced_pair()
            {
                return StaticVarLookup::Valid {
                    val: r_val.clone(),
                    raw: Some(r_raw.to_owned()),
                    tainted: false,
                };
            }
            if let Some(raw) = self.env.theme_vars.get(id) {
                return match parse_static_css_value(raw) {
                    Some(v) => StaticVarLookup::Valid {
                        val: v,
                        raw: Some(raw.to_owned()),
                        tainted: false,
                    },
                    None => StaticVarLookup::GuaranteedInvalid,
                };
            }
            return StaticVarLookup::Missing(name.to_owned());
        }
        if self.fast_inherited_only {
            if let Some(missing) = self
                .inherited
                .missing_theme_causes()
                .and_then(|m| m.get(&id))
                && self.env.is_strict_missing_var(missing)
            {
                return StaticVarLookup::Missing(missing.clone());
            }
            if let Some((ast, raw)) = self.lookup_inherited_ast_and_raw(id) {
                let tainted = self
                    .inherited
                    .attr_tainted_custom()
                    .is_some_and(|s| s.contains(&id));
                return StaticVarLookup::Valid {
                    val: ast,
                    raw,
                    tainted,
                };
            }
            if matches!(
                self.inherited
                    .custom_props
                    .as_ref()
                    .and_then(|c| c.values.get(&id)),
                Some(CustomPropValue::GuaranteedInvalid)
            ) {
                return StaticVarLookup::GuaranteedInvalid;
            }
            return StaticVarLookup::Missing(name.to_owned());
        }
        if let Some(missing) = self.missing_theme_causes.get(&id)
            && self.env.is_strict_missing_var(missing)
        {
            return StaticVarLookup::Missing(missing.clone());
        }
        match self.slots.get(&id) {
            Some(StaticSlot::Valid { val, raw, tainted }) => StaticVarLookup::Valid {
                val: val.clone(),
                raw: raw.clone(),
                tainted: *tainted,
            },
            Some(_) => StaticVarLookup::GuaranteedInvalid,
            None => {
                if self.delta_from_inherited
                    && let Some(missing) = self
                        .inherited
                        .missing_theme_causes()
                        .and_then(|m| m.get(&id))
                    && self.env.is_strict_missing_var(missing)
                {
                    return StaticVarLookup::Missing(missing.clone());
                }
                if let Some((ast, raw)) = self.lookup_inherited_ast_and_raw(id) {
                    let tainted = self
                        .inherited
                        .attr_tainted_custom()
                        .is_some_and(|s| s.contains(&id));
                    return StaticVarLookup::Valid {
                        val: ast,
                        raw,
                        tainted,
                    };
                }
                if self.delta_base.is_some()
                    && !self.delta_from_inherited
                    && let Some(entry) = self.env.theme_vars.typed_entry(id)
                    && let Some((r_raw, r_val)) = entry.reduced_pair()
                {
                    return StaticVarLookup::Valid {
                        val: r_val.clone(),
                        raw: Some(r_raw.to_owned()),
                        tainted: false,
                    };
                }
                if let Some(CustomPropValue::Valid(s)) =
                    self.delta_base.and_then(|b| b.values.get(&id))
                {
                    return match parse_static_css_value(s) {
                        Some(v) => StaticVarLookup::Valid {
                            val: v,
                            raw: Some(s.clone()),
                            tainted: self.delta_from_inherited
                                && self
                                    .inherited
                                    .attr_tainted_custom()
                                    .is_some_and(|set| set.contains(&id)),
                        },
                        None => StaticVarLookup::GuaranteedInvalid,
                    };
                }
                if let Some(CustomPropValue::GuaranteedInvalid) =
                    self.delta_base.and_then(|b| b.values.get(&id))
                {
                    return StaticVarLookup::GuaranteedInvalid;
                }
                StaticVarLookup::Missing(name.to_owned())
            }
        }
    }

    /// 在标准属性 `CssValue` AST 上执行零解析 `var()`/`attr()` 代换（保留原始数字词素并拦截 `attr()` 污点 `<url>`）。
    pub(crate) fn substitute_standard_value(
        &self,
        val: &CssValue,
        strict_missing: StrictMissing,
    ) -> Result<Option<(CssValue, Option<String>)>, ResolveError> {
        let mut ctx = StaticSubstCtx::new(
            self.facts,
            self.is_full_cascade(),
            true,
            MAX_SUBST_STEPS,
            |name| self.lookup_var_readonly(name),
        );
        match ctx.subst_val(val, 0) {
            SubstOutcome::Value {
                val: CssValue::RawTokens(_),
                ..
            }
            | SubstOutcome::Invalid
            | SubstOutcome::CycleAttr(_) => Ok(None),
            SubstOutcome::Value { val, raw, tainted } => {
                if tainted && css_value_contains_url_fn(&val) {
                    return Ok(None);
                }
                Ok(Some((val, raw)))
            }
            SubstOutcome::Missing(missing) => {
                if strict_missing.is_strict(&missing) {
                    Err(ResolveError::MissingThemeToken { name: missing })
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// 供关键帧时间线在纯静态模式下按 `base_style` 与 `env` 执行零解析 AST `var()` 代换。
    #[cfg(not(feature = "runtime-css"))]
    pub(crate) fn substitute_keyframe_ast(
        val: &CssValue,
        base_style: &ComputedStyle,
        env: &Environment,
    ) -> Option<(CssValue, Option<String>)> {
        let dummy_facts = Facts::default();
        let full_cascade = env.capability.profile() == CapabilityProfile::FullCascade;
        let mut ctx =
            StaticSubstCtx::new(&dummy_facts, full_cascade, true, MAX_SUBST_STEPS, |name| {
                match lookup_keyframe_var(name, base_style, env) {
                    Some((v, raw)) => StaticVarLookup::Valid {
                        val: v,
                        raw,
                        tainted: false,
                    },
                    None => StaticVarLookup::Missing(name.to_owned()),
                }
            });
        match ctx.subst_val(val, 0) {
            SubstOutcome::Value {
                val: CssValue::RawTokens(_),
                ..
            }
            | SubstOutcome::Invalid
            | SubstOutcome::Missing(_)
            | SubstOutcome::CycleAttr(_) => None,
            SubstOutcome::Value { val, raw, .. } => Some((val, raw)),
        }
    }

    /// 静态模式 `direction` 优先求值（对齐 `resolve_direction`：`dir` 提示、IACVT 不可透传下层规则、`CURRENT` 复检）。
    pub(crate) fn resolve_direction_static(
        &self,
        cands: &[RawCandidate],
        facts: &Facts,
        inherited: &Inherited,
        has_parent: bool,
        env: &Environment,
        _record_trace: bool,
    ) -> Result<(CascadeDirection, bool, Option<PropertyTrace>), ResolveError> {
        let fallback_dir =
            resolve_facts_direction_hint(facts, !has_parent).unwrap_or(inherited.direction);
        if cands.is_empty() {
            return Ok((fallback_dir, false, None));
        }
        let order = super::sort_util::sorted_indices_by_cascade_key(cands, |c| c.key);
        let strict_missing = StrictMissing::from_env(env);
        let mut max_ll: Option<u32> = None;
        let mut reverted_past_author = false;
        let mut chosen: Option<CssValue> = None;
        for &idx in order.iter().rev() {
            let c = &cands[idx];
            if max_ll.is_some_and(|lim| c.logical_layer >= lim) {
                continue;
            }
            if let Value::Wide(kw) = c.decl.value {
                match kw.to_css() {
                    CssWideKeyword::RevertLayer => {
                        max_ll = Some(c.logical_layer);
                        continue;
                    }
                    CssWideKeyword::Revert => {
                        reverted_past_author = true;
                        break;
                    }
                    other => {
                        chosen = Some(CssValue::Wide(other));
                        break;
                    }
                }
            }
            let raw_val = c.decl.value.to_css_value_cow();
            let effective = if c.decl.value.has_var_or_attr() {
                match self.substitute_standard_value(&raw_val, strict_missing)? {
                    Some((sub_val, sub_raw)) => {
                        let raw_owned;
                        let raw_check = match sub_raw.as_deref() {
                            Some(r) => r,
                            None => {
                                raw_owned = serialize_css_value_raw(&sub_val);
                                raw_owned.as_str()
                            }
                        };
                        if env
                            .capability
                            .check_substituted_property_value(
                                StandardProperty::Direction,
                                &sub_val,
                                raw_check,
                            )
                            .is_ok()
                        {
                            match sub_val {
                                CssValue::Wide(CssWideKeyword::RevertLayer) => {
                                    max_ll = Some(c.logical_layer);
                                    continue;
                                }
                                CssValue::Wide(CssWideKeyword::Revert) => {
                                    reverted_past_author = true;
                                    break;
                                }
                                other => other,
                            }
                        } else {
                            CssValue::Wide(CssWideKeyword::Inherit)
                        }
                    }
                    None => CssValue::Wide(CssWideKeyword::Inherit),
                }
            } else {
                raw_val.into_owned()
            };
            chosen = Some(effective);
            break;
        }
        let Some(effective) = chosen else {
            let dir = if reverted_past_author {
                inherited.direction
            } else {
                fallback_dir
            };
            return Ok((dir, false, None));
        };
        let dir = match &effective {
            CssValue::Wide(CssWideKeyword::Initial) => CascadeDirection::Ltr,
            CssValue::Wide(CssWideKeyword::Inherit | CssWideKeyword::Unset) => inherited.direction,
            CssValue::Ident(s) if s.eq_ignore_ascii_case("rtl") => CascadeDirection::Rtl,
            CssValue::Ident(s) if s.eq_ignore_ascii_case("ltr") => CascadeDirection::Ltr,
            _ => inherited.direction,
        };
        Ok((dir, true, None))
    }

    /// 将最终自定义属性提交到 [`ComputedStyle`] 并维护 `slots` / `inherited_registered` / `static_custom_ast` / `attr_tainted_custom` 传播。
    pub(crate) fn commit_into_style(
        &self,
        style: &mut ComputedStyle,
        _traces: &mut BTreeMap<String, PropertyTrace>,
        _record_trace: bool,
    ) {
        let theme_id = self.env.theme_vars.theme_cache_id().unwrap_or(0);
        if self.fast_root_theme_only {
            style.custom = self.env.theme_vars.root_custom_props().cloned();
            if theme_id != 0 {
                let prop = style.prop_state_mut();
                prop.overridden_theme_vars = ThemeVarMask::EMPTY;
                prop.theme_cache_id = theme_id;
            }
            return;
        }
        if self.fast_inherited_only {
            style.custom = self.inherited.custom_props.clone();
            if self.inherited.inherited_theme_id.0 != 0
                || !self.inherited.overridden_theme_vars.is_empty()
                || self.inherited.static_custom_ast().is_some()
            {
                let prop = style.prop_state_mut();
                prop.overridden_theme_vars = self.inherited.overridden_theme_vars;
                prop.theme_cache_id = self.inherited.inherited_theme_id.0;
                prop.static_custom_ast = self.inherited.static_custom_ast().cloned();
            }
            if let Some(tainted) = self.inherited.attr_tainted_custom() {
                style.cssom_mut().attr_tainted_custom = Some(Arc::clone(tainted));
            }
            if let Some(causes) = self.inherited.missing_theme_causes() {
                style.cssom_mut().missing_theme_causes = Some(Arc::clone(causes));
            }
            return;
        }

        let mut overridden_mask = if self.facts.is_root() || !self.inherited.from_parent {
            ThemeVarMask::EMPTY
        } else {
            self.inherited.overridden_theme_vars
        };
        let eff_theme_id = if self.facts.is_root() || !self.inherited.from_parent {
            if self.root_overrides_derived_dep {
                0
            } else {
                theme_id
            }
        } else if self.inherited.inherited_theme_id.0 == theme_id {
            theme_id
        } else {
            0
        };
        for &id in self.slots.keys().chain(self.prop_defs.keys()) {
            if let Some(slot) = theme_var_slot_from_name(id.as_str()) {
                overridden_mask.insert(slot);
            }
        }

        let mut custom_map: BTreeMap<CustomPropId, CustomPropValue> = self
            .delta_base
            .map(|base| base.values.clone())
            .unwrap_or_default();
        let mut reg_map: BTreeMap<CustomPropId, CustomPropValue> = BTreeMap::new();
        let mut inherited_reg_map: BTreeMap<CustomPropId, CustomPropValue> = BTreeMap::new();
        let mut ast_map: BTreeMap<CustomPropId, CssValue> =
            if !self.facts.is_root() && self.inherited.from_parent {
                self.inherited
                    .static_custom_ast()
                    .map(|m| (**m).clone())
                    .unwrap_or_default()
            } else {
                BTreeMap::new()
            };
        let mut tainted_set: BTreeSet<CustomPropId> =
            if !self.facts.is_root() && self.inherited.from_parent {
                self.inherited
                    .attr_tainted_custom()
                    .map(|s| (**s).clone())
                    .unwrap_or_default()
            } else {
                BTreeSet::new()
            };
        let mut missing_map: BTreeMap<CustomPropId, String> =
            if !self.facts.is_root() && self.inherited.from_parent {
                self.inherited
                    .missing_theme_causes()
                    .map(|m| (**m).clone())
                    .unwrap_or_default()
            } else {
                BTreeMap::new()
            };

        for (&id, raw_val) in &self.resolved_raw {
            if self.sheet_default_only.contains(&id) {
                continue;
            }
            let slot_tainted = matches!(
                self.slots.get(&id),
                Some(StaticSlot::Valid { tainted: true, .. })
            );
            if slot_tainted {
                tainted_set.insert(id);
            } else {
                tainted_set.remove(&id);
            }
            if let Some(def) = self.prop_defs.get(&id) {
                reg_map.insert(id, raw_val.clone());
                custom_map.remove(&id);
                if def.inherits {
                    inherited_reg_map.insert(id, raw_val.clone());
                    if let Some(StaticSlot::Valid { val, .. }) = self.slots.get(&id) {
                        ast_map.insert(id, val.clone());
                    } else {
                        ast_map.remove(&id);
                    }
                    if let Some(m) = self.missing_theme_causes.get(&id) {
                        missing_map.insert(id, m.clone());
                    } else {
                        missing_map.remove(&id);
                    }
                } else {
                    ast_map.remove(&id);
                    missing_map.remove(&id);
                    tainted_set.remove(&id);
                }
            } else {
                custom_map.insert(id, raw_val.clone());
                if let Some(m) = self.missing_theme_causes.get(&id) {
                    missing_map.insert(id, m.clone());
                } else {
                    missing_map.remove(&id);
                }
                match self.slots.get(&id) {
                    Some(StaticSlot::Valid { val, .. }) => {
                        let same_as_theme = self
                            .env
                            .theme_vars
                            .typed_entry(id)
                            .and_then(|e| e.reduced_pair())
                            .is_some_and(|(r_raw, _)| raw_val.as_valid() == Some(r_raw));
                        if same_as_theme {
                            ast_map.remove(&id);
                        } else {
                            ast_map.insert(id, val.clone());
                        }
                    }
                    _ => {
                        ast_map.remove(&id);
                    }
                }
            }
        }

        style.custom =
            (!custom_map.is_empty()).then(|| Arc::new(CustomProps { values: custom_map }));
        style.slots = (!reg_map.is_empty()).then(|| Arc::new(RegisteredProps { values: reg_map }));
        if !inherited_reg_map.is_empty() {
            style.cssom_mut().inherited_registered = Some(Arc::new(inherited_reg_map));
        }
        if eff_theme_id != 0 || !overridden_mask.is_empty() || !ast_map.is_empty() {
            let prop = style.prop_state_mut();
            prop.overridden_theme_vars = overridden_mask;
            prop.theme_cache_id = eff_theme_id;
            prop.static_custom_ast = (!ast_map.is_empty()).then(|| Arc::new(ast_map));
        }
        if !tainted_set.is_empty() {
            style.cssom_mut().attr_tainted_custom = Some(Arc::new(tainted_set));
        }
        if !missing_map.is_empty() {
            style.cssom_mut().missing_theme_causes = Some(Arc::new(missing_map));
        }
    }
}

#[cfg(not(feature = "runtime-css"))]
fn lookup_keyframe_var(
    name: &str,
    base_style: &ComputedStyle,
    env: &Environment,
) -> Option<(CssValue, Option<String>)> {
    let id = CustomPropId::lookup_existing(name)?;
    if let Some(val) = base_style.slots.as_deref().and_then(|s| s.values.get(&id)) {
        return val
            .as_valid()
            .and_then(|s| parse_static_css_value(s).map(|v| (v, Some(s.to_owned()))));
    }
    if let Some(ast) = base_style.static_custom_ast().and_then(|m| m.get(&id)) {
        let raw = base_style
            .custom
            .as_deref()
            .and_then(|c| c.values.get(&id))
            .and_then(|v| v.as_valid().map(str::to_owned));
        return Some((ast.clone(), raw));
    }
    if let Some(val) = base_style.custom.as_deref().and_then(|c| c.values.get(&id)) {
        return match val {
            CustomPropValue::Valid(s) => {
                if let Some(entry) = env.theme_vars.typed_entry(id)
                    && let Some((r_raw, r_val)) = entry.reduced_pair()
                    && r_raw == s.as_str()
                {
                    return Some((r_val.clone(), Some(s.clone())));
                }
                parse_static_css_value(s).map(|v| (v, Some(s.clone())))
            }
            CustomPropValue::GuaranteedInvalid => None,
        };
    }
    if let Some(entry) = env.theme_vars.typed_entry(id)
        && let Some((r_raw, r_val)) = entry.reduced_pair()
    {
        return Some((r_val.clone(), Some(r_raw.to_owned())));
    }
    env.theme_vars
        .get(id)
        .and_then(|s| parse_static_css_value(s).map(|v| (v, Some(s.to_owned()))))
}
