//! 自定义属性最终提交到 [`ComputedStyle`] 与供标准属性求值查表的只读视图。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css_value_parse::lexer::trim_css_ascii_ws;
use zenui_css_value_parse::value::CssValue;

use super::computed::{ComputedStyle, CustomPropValue, CustomProps, RegisteredProps};
use super::property::CustomPropId;
use super::resolve_custom::{CustomResolver, SlotState};
use super::theme_palette::{ThemeVarMask, theme_var_slot_from_name};
use super::written::PropertyTrace;

pub(super) enum CustomLookup {
    Pending,
    Valid { value: String, attr_tainted: bool },
    GuaranteedInvalid,
    Missing(String),
}

pub(crate) enum VarLookup {
    Valid { value: String, attr_tainted: bool },
    GuaranteedInvalid,
    Missing(String),
}

impl<'a> CustomResolver<'a> {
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

    /// 零分配快路径：当无回退的单一 `var(--token)` 确定直达未修改、无污点的纯字面量/预归约 `ThemeVars` 条目时，
    /// 直接返回其归约文本切片与预解析 `&CssValue`（跳过词法化、替换写入器与复解析）。
    #[inline]
    pub(crate) fn lookup_direct_theme_var(
        &self,
        id: CustomPropId,
        for_font_size: bool,
    ) -> Option<(&'a str, Option<&'a CssValue>)> {
        if for_font_size && self.needs_text_scale_track() {
            return None;
        }
        let pure_theme_hit = if self.fast_root_theme_only
            || (self.fast_inherited_only && self.inherited_is_pure_theme())
            || (self.delta_base.is_some()
                && !self.states.contains_key(&id)
                && (!self.delta_from_inherited || self.inherited_is_pure_theme()))
        {
            true
        } else if self.inherited.from_parent
            && self.inherited.attr_tainted_custom().is_none()
            && self.inherited.missing_theme_causes().is_none()
            && let Some(tid) = self.env.theme_vars.theme_cache_id()
            && self.inherited.inherited_theme_id.0 == tid
            && !self.states.contains_key(&id)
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
        self.env.theme_vars.cached_parsed_value(id)
    }

    pub(crate) fn lookup_font_size_unscaled(&self, name: &str) -> Option<&str> {
        if self.fast_root_theme_only {
            return None;
        }
        let id = CustomPropId::lookup_existing(name)?;
        if self.fast_inherited_only {
            return self
                .inherited
                .font_size_custom_unscaled()
                .and_then(|m| m.get(&id))
                .map(String::as_str);
        }
        self.font_size_custom_unscaled.get(&id).map(String::as_str)
    }

    /// 零分配快速判定：`name` 在当前作用域是否确定缺失或为 guaranteed-invalid（用于静态 `var(--x, fallback)` 快路径）。
    #[inline]
    pub(crate) fn is_var_missing_or_invalid(&self, name: &str, for_font_size: bool) -> bool {
        let Some(id) = CustomPropId::lookup_existing(name) else {
            return true;
        };
        if for_font_size && self.lookup_font_size_unscaled(name).is_some() {
            return false;
        }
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
        match self.states.get(&id) {
            Some(SlotState::Done(CustomPropValue::Valid(_))) => false,
            Some(SlotState::Done(CustomPropValue::GuaranteedInvalid))
            | Some(SlotState::Pending { .. }) => true,
            None => {
                if let Some(base) = self.delta_base {
                    if self.delta_from_inherited
                        && let Some(missing) = self
                            .inherited
                            .missing_theme_causes()
                            .and_then(|m| m.get(&id))
                        && self.env.is_strict_missing_var(missing)
                    {
                        return true;
                    }
                    !matches!(base.values.get(&id), Some(CustomPropValue::Valid(_)))
                } else {
                    true
                }
            }
        }
    }

    /// 供标准属性 `var()` 代换查表：区分已定义合法值、已定义但 GI 与完全缺失（含嵌套缺失主题令牌）。
    pub(crate) fn lookup_for_var(&self, name: &str) -> VarLookup {
        let Some(id) = CustomPropId::lookup_existing(name) else {
            return VarLookup::Missing(name.to_owned());
        };
        if self.fast_root_theme_only {
            return match self.env.theme_vars.reduced_get(id) {
                Some(raw) => VarLookup::Valid {
                    value: raw.to_owned(),
                    attr_tainted: false,
                },
                None => VarLookup::Missing(name.to_owned()),
            };
        }
        if self.fast_inherited_only {
            if let Some(missing) = self
                .inherited
                .missing_theme_causes()
                .and_then(|m| m.get(&id))
                && self.env.is_strict_missing_var(missing)
            {
                return VarLookup::Missing(missing.clone());
            }
            return match self
                .inherited
                .custom_props
                .as_ref()
                .and_then(|c| c.values.get(&id))
            {
                Some(CustomPropValue::Valid(s)) => VarLookup::Valid {
                    value: s.clone(),
                    attr_tainted: self
                        .inherited
                        .attr_tainted_custom()
                        .is_some_and(|set| set.contains(&id)),
                },
                Some(CustomPropValue::GuaranteedInvalid) => VarLookup::GuaranteedInvalid,
                None => VarLookup::Missing(name.to_owned()),
            };
        }
        if let Some(missing) = self.missing_theme_causes.get(&id)
            && self.env.is_strict_missing_var(missing)
        {
            return VarLookup::Missing(missing.clone());
        }
        match self.states.get(&id) {
            Some(SlotState::Done(CustomPropValue::Valid(s))) => VarLookup::Valid {
                value: s.clone(),
                attr_tainted: self.attr_tainted.contains(&id),
            },
            Some(SlotState::Done(CustomPropValue::GuaranteedInvalid))
            | Some(SlotState::Pending { .. }) => VarLookup::GuaranteedInvalid,
            None => {
                if let Some(base) = self.delta_base {
                    if self.delta_from_inherited
                        && let Some(missing) = self
                            .inherited
                            .missing_theme_causes()
                            .and_then(|m| m.get(&id))
                        && self.env.is_strict_missing_var(missing)
                    {
                        return VarLookup::Missing(missing.clone());
                    }
                    match base.values.get(&id) {
                        Some(CustomPropValue::Valid(s)) => VarLookup::Valid {
                            value: s.clone(),
                            attr_tainted: self.delta_from_inherited
                                && self
                                    .inherited
                                    .attr_tainted_custom()
                                    .is_some_and(|set| set.contains(&id)),
                        },
                        Some(CustomPropValue::GuaranteedInvalid) => VarLookup::GuaranteedInvalid,
                        None => VarLookup::Missing(name.to_owned()),
                    }
                } else {
                    VarLookup::Missing(name.to_owned())
                }
            }
        }
    }

    pub(crate) fn commit_into_style(
        &self,
        style: &mut ComputedStyle,
        traces: &mut BTreeMap<String, PropertyTrace>,
        record_trace: bool,
    ) {
        if self.fast_root_theme_only {
            if let Some(root_cp) = self.env.theme_vars.root_custom_props()
                && !root_cp.values.is_empty()
            {
                style.custom = Some(Arc::clone(root_cp));
            }
            if let Some(tid) = self.env.theme_vars.theme_cache_id() {
                let ps = style.prop_state_mut();
                ps.theme_cache_id = tid;
                ps.overridden_theme_vars = ThemeVarMask::EMPTY;
            }
            return;
        }
        if self.fast_inherited_only {
            if let Some(ref custom) = self.inherited.custom_props
                && !custom.values.is_empty()
            {
                style.custom = Some(Arc::clone(custom));
            }
            if self.inherited.inherited_theme_id.0 != 0 {
                let ps = style.prop_state_mut();
                ps.theme_cache_id = self.inherited.inherited_theme_id.0;
                ps.overridden_theme_vars = self.inherited.overridden_theme_vars;
            }
            if let Some(unscaled) = self.inherited.font_size_custom_unscaled()
                && !unscaled.is_empty()
            {
                style.cssom_mut().font_size_custom_unscaled = Some(Arc::clone(unscaled));
            }
            if let Some(tainted) = self.inherited.attr_tainted_custom()
                && !tainted.is_empty()
            {
                style.cssom_mut().attr_tainted_custom = Some(Arc::clone(tainted));
            }
            if let Some(causes) = self.inherited.missing_theme_causes()
                && !causes.is_empty()
            {
                if causes.values().all(|c| self.env.is_strict_missing_var(c)) {
                    style.cssom_mut().missing_theme_causes = Some(Arc::clone(causes));
                } else {
                    let filtered: BTreeMap<CustomPropId, String> = causes
                        .iter()
                        .filter(|(_, c)| self.env.is_strict_missing_var(c))
                        .map(|(&k, v)| (k, v.clone()))
                        .collect();
                    if !filtered.is_empty() {
                        style.cssom_mut().missing_theme_causes = Some(Arc::new(filtered));
                    }
                }
            }
            return;
        }
        if let Some(base_custom) = self.delta_base {
            let mut reg_map = BTreeMap::new();
            let mut inherited_reg_map = BTreeMap::new();
            let mut custom_changed = false;
            for (&id, state) in &self.states {
                let SlotState::Done(val) = state else {
                    continue;
                };
                if let Some(def) = self.prop_defs.get(&id) {
                    reg_map.insert(id, val.clone());
                    if def.inherits {
                        inherited_reg_map.insert(id, val.clone());
                    }
                    if base_custom.values.contains_key(&id) {
                        custom_changed = true;
                    }
                } else if !self.sheet_default_only.contains(&id)
                    && base_custom.values.get(&id) != Some(val)
                {
                    custom_changed = true;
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
                style.cssom_mut().inherited_registered = Some(Arc::new(inherited_reg_map));
            }
            if custom_changed {
                let mut merged = base_custom.values.clone();
                for (&id, state) in &self.states {
                    let SlotState::Done(val) = state else {
                        continue;
                    };
                    if self.prop_defs.contains_key(&id) {
                        merged.remove(&id);
                    } else if !self.sheet_default_only.contains(&id) {
                        merged.insert(id, val.clone());
                    }
                }
                if !merged.is_empty() {
                    style.custom = Some(Arc::new(CustomProps { values: merged }));
                }
            } else if !base_custom.values.is_empty() {
                style.custom = Some(Arc::clone(base_custom));
            }
            if !self.font_size_custom_unscaled.is_empty() {
                style.cssom_mut().font_size_custom_unscaled =
                    Some(Arc::new(self.font_size_custom_unscaled.clone()));
            }
            let base_tainted = self
                .delta_from_inherited
                .then_some(self.inherited.attr_tainted_custom())
                .flatten();
            let mut tainted_changed = false;
            for (&id, state) in &self.states {
                if let SlotState::Done(val) = state {
                    let next =
                        matches!(val, CustomPropValue::Valid(_)) && self.attr_tainted.contains(&id);
                    let prev = base_tainted.is_some_and(|s| s.contains(&id));
                    if next != prev {
                        tainted_changed = true;
                        break;
                    }
                }
            }
            if tainted_changed {
                let mut tainted_set = base_tainted.map(|s| (**s).clone()).unwrap_or_default();
                for (&id, state) in &self.states {
                    if let SlotState::Done(val) = state {
                        if matches!(val, CustomPropValue::Valid(_))
                            && self.attr_tainted.contains(&id)
                        {
                            tainted_set.insert(id);
                        } else {
                            tainted_set.remove(&id);
                        }
                    }
                }
                if !tainted_set.is_empty() {
                    style.cssom_mut().attr_tainted_custom = Some(Arc::new(tainted_set));
                }
            } else if let Some(bt) = base_tainted
                && !bt.is_empty()
            {
                style.cssom_mut().attr_tainted_custom = Some(Arc::clone(bt));
            }
            let base_missing = self
                .delta_from_inherited
                .then_some(self.inherited.missing_theme_causes())
                .flatten();
            let has_delta_missing = self.states.keys().any(|id| {
                self.missing_theme_causes.contains_key(id)
                    || base_missing.is_some_and(|m| m.contains_key(id))
            });
            if !has_delta_missing {
                if let Some(bm) = base_missing
                    && !bm.is_empty()
                {
                    if bm.values().all(|c| self.env.is_strict_missing_var(c)) {
                        style.cssom_mut().missing_theme_causes = Some(Arc::clone(bm));
                    } else {
                        let filtered: BTreeMap<CustomPropId, String> = bm
                            .iter()
                            .filter(|(_, c)| self.env.is_strict_missing_var(c))
                            .map(|(&k, v)| (k, v.clone()))
                            .collect();
                        if !filtered.is_empty() {
                            style.cssom_mut().missing_theme_causes = Some(Arc::new(filtered));
                        }
                    }
                }
            } else {
                let mut missing_map: BTreeMap<CustomPropId, String> = base_missing
                    .map(|m| {
                        m.iter()
                            .filter(|(_, c)| self.env.is_strict_missing_var(c))
                            .map(|(&k, v)| (k, v.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                for (&id, state) in &self.states {
                    if !matches!(state, SlotState::Done(_)) {
                        continue;
                    }
                    missing_map.remove(&id);
                    if let Some(cause) = self.missing_theme_causes.get(&id)
                        && self.env.is_strict_missing_var(cause)
                        && (self.prop_defs.contains_key(&id)
                            || !self.sheet_default_only.contains(&id))
                    {
                        missing_map.insert(id, cause.clone());
                    }
                }
                if !missing_map.is_empty() {
                    let arc = match base_missing {
                        Some(inherited) if inherited.as_ref() == &missing_map => {
                            Arc::clone(inherited)
                        }
                        _ => Arc::new(missing_map),
                    };
                    style.cssom_mut().missing_theme_causes = Some(arc);
                }
            }
            let base_tid = if self.delta_from_inherited {
                self.inherited.inherited_theme_id.0
            } else {
                self.env.theme_vars.theme_cache_id().unwrap_or(0)
            };
            if base_tid != 0 {
                let mut overridden = if self.delta_from_inherited {
                    self.inherited.overridden_theme_vars
                } else {
                    ThemeVarMask::EMPTY
                };
                for &id in self.states.keys() {
                    if let Some(slot) = theme_var_slot_from_name(id.as_str()) {
                        overridden.insert(slot);
                    }
                }
                let ps = style.prop_state_mut();
                ps.theme_cache_id = base_tid;
                ps.overridden_theme_vars = overridden;
            }
            return;
        }
        let reuse_inherited_custom = !self.facts.is_root()
            && self.inherited.from_parent
            && self.ephemeral_custom_props.is_empty()
            && self
                .raw_custom
                .keys()
                .all(|id| self.prop_defs.contains_key(id))
            && self.inherited.custom_props.as_ref().is_some_and(|c| {
                !c.values.is_empty() && !c.values.keys().any(|id| self.prop_defs.contains_key(id))
            });
        let mut reg_map = BTreeMap::new();
        let mut inherited_reg_map = BTreeMap::new();
        let mut custom_map = BTreeMap::new();
        let mut tainted_set = BTreeSet::new();
        let mut missing_map = BTreeMap::new();
        for (&id, state) in &self.states {
            let SlotState::Done(val) = state else {
                continue;
            };
            if matches!(val, CustomPropValue::Valid(_)) && self.attr_tainted.contains(&id) {
                tainted_set.insert(id);
            }
            if let Some(cause) = self.missing_theme_causes.get(&id)
                && self.env.is_strict_missing_var(cause)
                && (self.prop_defs.contains_key(&id) || !self.sheet_default_only.contains(&id))
            {
                missing_map.insert(id, cause.clone());
            }
            if let Some(def) = self.prop_defs.get(&id) {
                reg_map.insert(id, val.clone());
                if def.inherits {
                    inherited_reg_map.insert(id, val.clone());
                }
            } else if !reuse_inherited_custom && !self.sheet_default_only.contains(&id) {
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
            style.cssom_mut().inherited_registered = Some(Arc::new(inherited_reg_map));
        }
        if reuse_inherited_custom {
            style.custom = self.inherited.custom_props.clone();
        } else if !custom_map.is_empty() {
            style.custom = Some(Arc::new(CustomProps { values: custom_map }));
        }
        if !self.font_size_custom_unscaled.is_empty() {
            style.cssom_mut().font_size_custom_unscaled =
                Some(Arc::new(self.font_size_custom_unscaled.clone()));
        }
        if !tainted_set.is_empty() {
            style.cssom_mut().attr_tainted_custom = Some(Arc::new(tainted_set));
        }
        if !missing_map.is_empty() {
            let arc = match self.inherited.missing_theme_causes() {
                Some(inherited) if inherited.as_ref() == &missing_map => Arc::clone(inherited),
                _ => Arc::new(missing_map),
            };
            style.cssom_mut().missing_theme_causes = Some(arc);
        }
        if self.facts.is_root()
            && let Some(tid) = self.env.theme_vars.theme_cache_id()
            && let Some(root_cp) = self.env.theme_vars.root_custom_props()
        {
            let mut overridden = ThemeVarMask::EMPTY;
            for (&id, base_val) in &root_cp.values {
                if let Some(slot) = theme_var_slot_from_name(id.as_str()) {
                    let effective = style
                        .cssom()
                        .and_then(|c| c.inherited_registered.as_ref())
                        .and_then(|m| m.get(&id))
                        .or_else(|| style.custom.as_ref().and_then(|c| c.values.get(&id)));
                    if effective != Some(base_val) {
                        overridden.insert(slot);
                    }
                }
            }
            let ps = style.prop_state_mut();
            ps.theme_cache_id = tid;
            ps.overridden_theme_vars = overridden;
        } else if !self.facts.is_root()
            && self.inherited.from_parent
            && self.inherited.inherited_theme_id.0 != 0
        {
            let mut overridden = self.inherited.overridden_theme_vars;
            for &id in self.states.keys().chain(self.prop_defs.keys()) {
                if let Some(slot) = theme_var_slot_from_name(id.as_str()) {
                    overridden.insert(slot);
                }
            }
            let ps = style.prop_state_mut();
            ps.theme_cache_id = self.inherited.inherited_theme_id.0;
            ps.overridden_theme_vars = overridden;
        }
    }
}
