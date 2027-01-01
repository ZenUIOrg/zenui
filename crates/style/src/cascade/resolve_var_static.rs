//! 纯静态模式（`not(feature = "runtime-css")`）的零解析 AST 级 `var()` 求值引擎。
//!
//! 全程不链接也不调用 `zenui-css-value-parse`：
//! - 内置 145 个主题变量直接经 [`ThemeVars::typed_entry`] 借用编译期类型化 `CssValue`（O(1)）；
//! - 继承自父节点的作者自定义属性直接复用 `InheritedRare::static_custom_ast`；
//! - `StaticSheet` 携带的 `@property initial-value` 与 `@theme default` 均为预解析 `CssValue` AST；
//! - 自定义属性、标准属性与关键帧共享同一套 AST 替换器（[`subst_ast_val`]），完整支持空回退省略、
//!   空白/逗号列表扁平拼接、`calc()`/`color-mix()` 嵌套代换、`:root` 派生变量动态重算、
//!   精确环污染（匹配 Tarjan SCC 语义）与 `strict_theme_tokens`。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css_ir::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, CssWideKeyword, ListSeparator,
};

use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited, RegisteredProps};
use super::facts::{Environment, Facts, ResolveError, StrictMissing};
use super::property::CustomPropId;
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES, RawCandidate};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::shorthand::serialize_css_value_raw;
use super::static_value_parse::parse_static_css_value;
use super::theme_palette::{ThemeVarMask, theme_var_slot_from_name};
use super::types::CascadeDirection;
use super::value::Value;
use super::written::PropertyTrace;

/// 单次静态 AST 代换允许产出的最大节点数，阻断恶意二元 DAG 放大。
const MAX_STATIC_AST_NODES: usize = 4_096;

#[derive(Clone)]
enum StaticSlot {
    Pending(CssValue),
    Visiting,
    Valid(CssValue),
    GuaranteedInvalid,
}

enum StaticVarLookup {
    Valid(CssValue),
    GuaranteedInvalid,
    Missing(String),
    Aborted,
}

enum SubstOutcome<T> {
    Value(T),
    Invalid,
    Missing(String),
}

/// 纯静态模式下的自定义属性与 `var()` 求值器（零 `zenui-css-value-parse` 依赖）。
pub(crate) struct StaticCustomResolver<'a> {
    prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
    prop_initial_asts: &'a BTreeMap<CustomPropId, Arc<CssValue>>,
    raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
    sheet_theme_defaults: &'a BTreeMap<CustomPropId, &'a str>,
    sheet_theme_defaults_ast: &'a BTreeMap<CustomPropId, &'a CssValue>,
    ephemeral_custom_props: &'a BTreeMap<CustomPropId, &'a str>,
    facts: &'a Facts,
    inherited: &'a Inherited,
    parent_style: Option<&'a ComputedStyle>,
    env: &'a Environment,
    slots: BTreeMap<CustomPropId, StaticSlot>,
    resolved_raw: BTreeMap<CustomPropId, CustomPropValue>,
    missing_theme_causes: BTreeMap<CustomPropId, String>,
    sheet_default_only: BTreeSet<CustomPropId>,
    visiting_stack: Vec<CustomPropId>,
    cycle_tainted: BTreeSet<CustomPropId>,
    fast_inherited_only: bool,
    fast_root_theme_only: bool,
    delta_base: Option<&'a Arc<CustomProps>>,
    delta_from_inherited: bool,
    root_overrides_derived_dep: bool,
}

impl<'a> StaticCustomResolver<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
        prop_initial_asts: &'a BTreeMap<CustomPropId, Arc<CssValue>>,
        raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
        sheet_theme_defaults: &'a BTreeMap<CustomPropId, &'a str>,
        sheet_theme_defaults_ast: &'a BTreeMap<CustomPropId, &'a CssValue>,
        ephemeral_custom_props: &'a BTreeMap<CustomPropId, &'a str>,
        facts: &'a Facts,
        inherited: &'a Inherited,
        parent_style: Option<&'a ComputedStyle>,
        env: &'a Environment,
    ) -> Self {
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
            && raw_custom.is_empty()
            && prop_defs.is_empty()
            && ephemeral_custom_props.is_empty()
            && env.theme_vars.is_pure_literal()
            && sheet_theme_defaults
                .keys()
                .all(|id| env.theme_vars.get(*id).is_some());
        let mut root_override_mask = ThemeVarMask::EMPTY;
        if facts.is_root() {
            for id in raw_custom
                .keys()
                .chain(sheet_theme_defaults.keys())
                .chain(ephemeral_custom_props.keys())
            {
                if let Some(slot) = theme_var_slot_from_name(id.as_str()) {
                    root_override_mask.insert(slot);
                }
            }
        }
        let dep_mask = env.theme_vars.derived_dep_mask();
        let root_overrides_derived_dep =
            facts.is_root() && !dep_mask.is_empty() && dep_mask.intersects(root_override_mask);
        let (delta_base, delta_from_inherited) = if fast_inherited_only || fast_root_theme_only {
            (None, false)
        } else if !facts.is_root() && inherited.from_parent {
            (inherited.custom_props.as_ref(), true)
        } else if facts.is_root() && !root_overrides_derived_dep && env.theme_vars.is_pure_literal()
        {
            (env.theme_vars.root_custom_props(), false)
        } else {
            (None, false)
        };
        Self {
            prop_defs,
            prop_initial_asts,
            raw_custom,
            sheet_theme_defaults,
            sheet_theme_defaults_ast,
            ephemeral_custom_props,
            facts,
            inherited,
            parent_style,
            env,
            slots: BTreeMap::new(),
            resolved_raw: BTreeMap::new(),
            missing_theme_causes: BTreeMap::new(),
            sheet_default_only: BTreeSet::new(),
            visiting_stack: Vec::new(),
            cycle_tainted: BTreeSet::new(),
            fast_inherited_only,
            fast_root_theme_only,
            delta_base,
            delta_from_inherited,
            root_overrides_derived_dep,
        }
    }

    #[inline]
    pub(crate) const fn revision(&self) -> u64 {
        0
    }

    pub(crate) fn resolve_all(&mut self) -> Result<(), ResolveError> {
        if self.fast_root_theme_only || self.fast_inherited_only {
            return Ok(());
        }

        // 1. `:root` 覆写被派生主题变量依赖的上游变量（如 `--radius` / `--focus-ring-width`）时，
        //    将受影响派生变量按其符号 AST 装入待求值槽位动态重算。
        let mut root_override_mask = ThemeVarMask::EMPTY;
        if self.facts.is_root() {
            for id in self
                .raw_custom
                .keys()
                .chain(self.sheet_theme_defaults.keys())
                .chain(self.ephemeral_custom_props.keys())
            {
                if let Some(slot) = theme_var_slot_from_name(id.as_str()) {
                    root_override_mask.insert(slot);
                }
            }
            if self.root_overrides_derived_dep {
                for (id, entry) in self.env.theme_vars.iter_typed_entries() {
                    if !entry.deps.is_empty() && entry.deps.intersects(root_override_mask) {
                        self.slots
                            .insert(id, StaticSlot::Pending(entry.symbolic.clone()));
                    }
                }
            }
            if self.delta_base.is_none() {
                for (id, raw) in self.env.theme_vars.iter() {
                    if self.slots.contains_key(&id) {
                        continue;
                    }
                    if let Some(entry) = self.env.theme_vars.typed_entry(id) {
                        self.slots
                            .insert(id, StaticSlot::Valid(entry.reduced_value.clone()));
                        self.resolved_raw
                            .insert(id, CustomPropValue::Valid(entry.reduced_raw.clone()));
                    } else if let Some(ast) = parse_static_css_value(raw) {
                        self.slots.insert(id, StaticSlot::Pending(ast));
                    } else {
                        self.slots.insert(id, StaticSlot::GuaranteedInvalid);
                        self.resolved_raw
                            .insert(id, CustomPropValue::GuaranteedInvalid);
                    }
                }
            }
        }

        // 2. 注入 `@property` 登记初始值与 `inherits: false` 重置语义。
        for (&id, def) in self.prop_defs {
            let init_ast = self
                .prop_initial_asts
                .get(&id)
                .map(|v| (**v).clone())
                .or_else(|| {
                    def.initial_value
                        .as_deref()
                        .and_then(parse_static_css_value)
                });
            if (!def.inherits || self.facts.is_root() || !self.has_inherited_var(id))
                && !self.slots.contains_key(&id)
            {
                if let Some(ast) = init_ast {
                    self.slots.insert(id, StaticSlot::Valid(ast));
                } else {
                    self.slots.insert(id, StaticSlot::GuaranteedInvalid);
                }
            }
        }

        // 3. 注入样式表 `@theme default` 最低优先级默认值。
        for (&id, &raw) in self.sheet_theme_defaults {
            if self.raw_custom.contains_key(&id)
                || self.ephemeral_custom_props.contains_key(&id)
                || self.slots.contains_key(&id)
                || self.has_inherited_var(id)
                || self.env.theme_vars.get(id).is_some()
            {
                continue;
            }
            self.sheet_default_only.insert(id);
            if let Some(&ast) = self.sheet_theme_defaults_ast.get(&id) {
                self.slots.insert(id, StaticSlot::Pending(ast.clone()));
            } else if let Some(ast) = parse_static_css_value(raw) {
                self.slots.insert(id, StaticSlot::Pending(ast));
            } else {
                self.slots.insert(id, StaticSlot::GuaranteedInvalid);
            }
        }

        // 4. 注入本元素命中规则的自定义属性胜出候选（按 CascadeKey 决胜并支持 revert / revert-layer）。
        let custom_ids: Vec<CustomPropId> = self.raw_custom.keys().copied().collect();
        for id in custom_ids {
            let cands = &self.raw_custom[&id];
            let order = super::sort_util::sorted_indices_by_cascade_key(cands, |c| c.key);
            let mut max_ll: Option<u32> = None;
            let mut winner: Option<&RawCandidate> = None;
            let mut reverted_all = false;
            for &idx in order.iter().rev() {
                let c = &cands[idx];
                if max_ll.is_some_and(|lim| c.logical_layer >= lim) {
                    continue;
                }
                match c.decl.value {
                    Value::Wide(kw) => match kw.to_css() {
                        CssWideKeyword::RevertLayer => {
                            max_ll = Some(c.logical_layer);
                            continue;
                        }
                        CssWideKeyword::Revert => {
                            reverted_all = true;
                            break;
                        }
                        _ => {
                            winner = Some(c);
                            break;
                        }
                    },
                    _ => {
                        winner = Some(c);
                        break;
                    }
                }
            }
            if reverted_all {
                self.apply_inherited_or_initial_slot(id);
                continue;
            }
            let Some(win) = winner else {
                continue;
            };
            match win.decl.value {
                Value::Empty => {
                    self.slots.insert(id, StaticSlot::Valid(CssValue::Empty));
                }
                Value::Wide(kw) => match kw.to_css() {
                    CssWideKeyword::Initial => self.apply_initial_slot(id),
                    CssWideKeyword::Inherit => self.apply_inherited_slot(id),
                    CssWideKeyword::Unset
                    | CssWideKeyword::Revert
                    | CssWideKeyword::RevertLayer => self.apply_inherited_or_initial_slot(id),
                },
                _ => {
                    let ast = win.decl.value.to_css_value_cow().into_owned();
                    self.slots.insert(id, StaticSlot::Pending(ast));
                }
            }
        }

        // 5. 注入动画帧级临时自定义属性（高于作者声明）。
        for (&id, &raw) in self.ephemeral_custom_props {
            if let Some(ast) = parse_static_css_value(raw) {
                self.slots.insert(id, StaticSlot::Pending(ast));
            } else {
                self.slots.insert(id, StaticSlot::GuaranteedInvalid);
            }
        }

        // 6. 记忆化求值全部 Pending 槽位（带精确环污染与展开步数预算）。
        let keys: Vec<CustomPropId> = self.slots.keys().copied().collect();
        let mut remaining_steps = MAX_SUBST_STEPS;
        for id in keys {
            let _ = self.eval_custom_slot(id, 0, &mut remaining_steps);
        }

        // 7. 序列化已求值槽位到 `resolved_raw`。
        for (&id, slot) in &self.slots {
            if self.resolved_raw.contains_key(&id) {
                continue;
            }
            match slot {
                StaticSlot::Valid(val) => {
                    let txt = if matches!(val, CssValue::Empty) {
                        String::new()
                    } else {
                        serialize_css_value_raw(val)
                    };
                    if txt.len() > MAX_VAR_EXPANDED_BYTES {
                        self.resolved_raw
                            .insert(id, CustomPropValue::GuaranteedInvalid);
                    } else {
                        self.resolved_raw.insert(id, CustomPropValue::Valid(txt));
                    }
                }
                StaticSlot::GuaranteedInvalid | StaticSlot::Pending(_) | StaticSlot::Visiting => {
                    self.resolved_raw
                        .insert(id, CustomPropValue::GuaranteedInvalid);
                }
            }
        }
        Ok(())
    }

    fn apply_initial_slot(&mut self, id: CustomPropId) {
        if let Some(ast) = self.prop_initial_asts.get(&id) {
            self.slots.insert(id, StaticSlot::Valid((**ast).clone()));
        } else if let Some(def) = self.prop_defs.get(&id)
            && let Some(raw) = def.initial_value.as_deref()
            && let Some(ast) = parse_static_css_value(raw)
        {
            self.slots.insert(id, StaticSlot::Valid(ast));
        } else {
            self.slots.insert(id, StaticSlot::GuaranteedInvalid);
        }
    }

    fn apply_inherited_slot(&mut self, id: CustomPropId) {
        if let Some(ast) = self.lookup_inherited_ast(id) {
            self.slots.insert(id, StaticSlot::Valid(ast));
        } else {
            self.slots.insert(id, StaticSlot::GuaranteedInvalid);
        }
    }

    fn apply_inherited_or_initial_slot(&mut self, id: CustomPropId) {
        let inherits = self.prop_defs.get(&id).is_none_or(|d| d.inherits);
        if inherits {
            if let Some(ast) = self.lookup_inherited_ast(id) {
                self.slots.insert(id, StaticSlot::Valid(ast));
                return;
            }
            if self.facts.is_root()
                && let Some(entry) = self.env.theme_vars.typed_entry(id)
            {
                self.slots
                    .insert(id, StaticSlot::Valid(entry.reduced_value.clone()));
                return;
            }
        }
        self.apply_initial_slot(id);
    }

    fn has_inherited_var(&self, id: CustomPropId) -> bool {
        if self.facts.is_root() || !self.inherited.from_parent {
            return false;
        }
        self.inherited
            .custom_props
            .as_ref()
            .is_some_and(|c| c.values.contains_key(&id))
    }

    fn lookup_inherited_ast(&self, id: CustomPropId) -> Option<CssValue> {
        if let Some(ast) = self.inherited.static_custom_ast().and_then(|m| m.get(&id)) {
            return Some(ast.clone());
        }
        if let Some(val) = self
            .inherited
            .custom_props
            .as_ref()
            .and_then(|c| c.values.get(&id))
        {
            return match val {
                CustomPropValue::Valid(s) => {
                    if let Some(entry) = self.env.theme_vars.typed_entry(id)
                        && entry.reduced_raw == *s
                    {
                        return Some(entry.reduced_value.clone());
                    }
                    parse_static_css_value(s)
                }
                CustomPropValue::GuaranteedInvalid => None,
            };
        }
        if let Some(parent) = self.parent_style
            && let Some(val) = parent.slots.as_deref().and_then(|s| s.values.get(&id))
            && let Some(s) = val.as_valid()
        {
            return parse_static_css_value(s);
        }
        None
    }

    fn eval_custom_slot(
        &mut self,
        id: CustomPropId,
        depth: usize,
        remaining_steps: &mut usize,
    ) -> StaticVarLookup {
        if depth > MAX_VAR_DEPTH || *remaining_steps == 0 {
            self.slots.insert(id, StaticSlot::GuaranteedInvalid);
            return StaticVarLookup::GuaranteedInvalid;
        }
        if self.cycle_tainted.contains(&id) {
            return StaticVarLookup::GuaranteedInvalid;
        }
        let pending = match self.slots.get(&id) {
            Some(StaticSlot::Valid(v)) => return StaticVarLookup::Valid(v.clone()),
            Some(StaticSlot::GuaranteedInvalid) => {
                if let Some(m) = self.missing_theme_causes.get(&id) {
                    return StaticVarLookup::Missing(m.clone());
                }
                return StaticVarLookup::GuaranteedInvalid;
            }
            Some(StaticSlot::Visiting) => {
                // 发现环：将当前活跃栈上从 `id` 到栈顶的全部节点标记为环污染，
                // 使其绝不通过自身 `var(..., fallback)` 逃逸（严格对齐 CSS Variables 1 / Tarjan SCC）。
                if let Some(pos) = self.visiting_stack.iter().position(|&x| x == id) {
                    for &member in &self.visiting_stack[pos..] {
                        self.cycle_tainted.insert(member);
                        self.slots.insert(member, StaticSlot::GuaranteedInvalid);
                    }
                } else {
                    self.cycle_tainted.insert(id);
                    self.slots.insert(id, StaticSlot::GuaranteedInvalid);
                }
                return StaticVarLookup::GuaranteedInvalid;
            }
            Some(StaticSlot::Pending(v)) => v.clone(),
            None => return StaticVarLookup::Missing(id.as_str().to_owned()),
        };

        self.slots.insert(id, StaticSlot::Visiting);
        self.visiting_stack.push(id);
        let mut nodes = 0usize;
        let outcome = subst_ast_val(
            &pending,
            false,
            depth,
            remaining_steps,
            &mut nodes,
            &mut |name, d, steps| {
                if self.cycle_tainted.contains(&id) {
                    return StaticVarLookup::Aborted;
                }
                let Some(dep_id) = CustomPropId::lookup_existing(name) else {
                    return StaticVarLookup::Missing(name.to_owned());
                };
                if self.slots.contains_key(&dep_id) {
                    let res = self.eval_custom_slot(dep_id, d, steps);
                    if self.cycle_tainted.contains(&id) {
                        return StaticVarLookup::Aborted;
                    }
                    return res;
                }
                if let Some(m) = self
                    .inherited
                    .missing_theme_causes()
                    .and_then(|map| map.get(&dep_id))
                {
                    return StaticVarLookup::Missing(m.clone());
                }
                if let Some(ast) = self.lookup_inherited_ast(dep_id) {
                    return StaticVarLookup::Valid(ast);
                }
                if self.facts.is_root() {
                    if let Some(entry) = self.env.theme_vars.typed_entry(dep_id) {
                        return StaticVarLookup::Valid(entry.reduced_value.clone());
                    }
                    if let Some(raw) = self.env.theme_vars.get(dep_id) {
                        return match parse_static_css_value(raw) {
                            Some(v) => StaticVarLookup::Valid(v),
                            None => StaticVarLookup::GuaranteedInvalid,
                        };
                    }
                }
                StaticVarLookup::Missing(name.to_owned())
            },
        );
        self.visiting_stack.pop();

        // 若本节点被内层调用标为环污染，无视任何局部回退结果，强制落入失败分支。
        let outcome = if self.cycle_tainted.contains(&id) {
            SubstOutcome::Invalid
        } else {
            outcome
        };

        match outcome {
            SubstOutcome::Value(val) => {
                self.slots.insert(id, StaticSlot::Valid(val.clone()));
                StaticVarLookup::Valid(val)
            }
            SubstOutcome::Missing(missing) => {
                if self.env.is_strict_missing_var(&missing) {
                    self.missing_theme_causes.insert(id, missing.clone());
                }
                self.finish_failed_custom_slot(id, Some(missing))
            }
            SubstOutcome::Invalid => self.finish_failed_custom_slot(id, None),
        }
    }

    fn finish_failed_custom_slot(
        &mut self,
        id: CustomPropId,
        missing: Option<String>,
    ) -> StaticVarLookup {
        if let Some(def) = self.prop_defs.get(&id)
            && def.syntax != PropertySyntax::Universal
            && let Some(init) = self
                .prop_initial_asts
                .get(&id)
                .map(|v| (**v).clone())
                .or_else(|| {
                    def.initial_value
                        .as_deref()
                        .and_then(parse_static_css_value)
                })
        {
            self.slots.insert(id, StaticSlot::Valid(init.clone()));
            return StaticVarLookup::Valid(init);
        }
        self.slots.insert(id, StaticSlot::GuaranteedInvalid);
        match missing {
            Some(m) if self.env.is_strict_missing_var(&m) => StaticVarLookup::Missing(m),
            _ => StaticVarLookup::GuaranteedInvalid,
        }
    }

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
        Some((entry.reduced_raw.as_str(), &entry.reduced_value))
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
            Some(StaticSlot::Valid(_)) => false,
            Some(_) => true,
            None => !matches!(
                self.delta_base.and_then(|b| b.values.get(&id)),
                Some(CustomPropValue::Valid(_))
            ),
        }
    }

    fn lookup_var_readonly(&self, name: &str) -> StaticVarLookup {
        let Some(id) = CustomPropId::lookup_existing(name) else {
            return StaticVarLookup::Missing(name.to_owned());
        };
        if self.fast_root_theme_only {
            if let Some(entry) = self.env.theme_vars.typed_entry(id) {
                return StaticVarLookup::Valid(entry.reduced_value.clone());
            }
            if let Some(raw) = self.env.theme_vars.get(id) {
                return match parse_static_css_value(raw) {
                    Some(v) => StaticVarLookup::Valid(v),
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
            if let Some(ast) = self.inherited.static_custom_ast().and_then(|m| m.get(&id)) {
                return StaticVarLookup::Valid(ast.clone());
            }
            if let Some(val) = self
                .inherited
                .custom_props
                .as_ref()
                .and_then(|c| c.values.get(&id))
            {
                return match val {
                    CustomPropValue::Valid(s) => {
                        if let Some(entry) = self.env.theme_vars.typed_entry(id)
                            && entry.reduced_raw == *s
                        {
                            return StaticVarLookup::Valid(entry.reduced_value.clone());
                        }
                        match parse_static_css_value(s) {
                            Some(v) => StaticVarLookup::Valid(v),
                            None => StaticVarLookup::GuaranteedInvalid,
                        }
                    }
                    CustomPropValue::GuaranteedInvalid => StaticVarLookup::GuaranteedInvalid,
                };
            }
            return StaticVarLookup::Missing(name.to_owned());
        }
        if let Some(missing) = self.missing_theme_causes.get(&id)
            && self.env.is_strict_missing_var(missing)
        {
            return StaticVarLookup::Missing(missing.clone());
        }
        match self.slots.get(&id) {
            Some(StaticSlot::Valid(v)) => StaticVarLookup::Valid(v.clone()),
            Some(_) => StaticVarLookup::GuaranteedInvalid,
            None => {
                if let Some(ast) = self.lookup_inherited_ast(id) {
                    return StaticVarLookup::Valid(ast);
                }
                if self.delta_base.is_some()
                    && !self.delta_from_inherited
                    && let Some(entry) = self.env.theme_vars.typed_entry(id)
                {
                    return StaticVarLookup::Valid(entry.reduced_value.clone());
                }
                if let Some(CustomPropValue::Valid(s)) =
                    self.delta_base.and_then(|b| b.values.get(&id))
                {
                    return match parse_static_css_value(s) {
                        Some(v) => StaticVarLookup::Valid(v),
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

    /// 在标准属性 `CssValue` AST 上执行零解析 `var()` 代换（支持 `strict_theme_tokens`）。
    pub(crate) fn substitute_standard_value(
        &self,
        val: &CssValue,
        strict_missing: StrictMissing,
    ) -> Result<Option<CssValue>, ResolveError> {
        let mut remaining_steps = MAX_SUBST_STEPS;
        let mut nodes = 0usize;
        match subst_ast_val(
            val,
            true,
            0,
            &mut remaining_steps,
            &mut nodes,
            &mut |name, _, _| self.lookup_var_readonly(name),
        ) {
            SubstOutcome::Value(CssValue::RawTokens(_)) | SubstOutcome::Invalid => Ok(None),
            SubstOutcome::Value(v) => Ok(Some(v)),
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
    ) -> Option<CssValue> {
        let mut remaining_steps = MAX_SUBST_STEPS;
        let mut nodes = 0usize;
        match subst_ast_val(
            val,
            true,
            0,
            &mut remaining_steps,
            &mut nodes,
            &mut |name, _, _| match lookup_keyframe_var(name, base_style, env) {
                Some(v) => StaticVarLookup::Valid(v),
                None => StaticVarLookup::Missing(name.to_owned()),
            },
        ) {
            SubstOutcome::Value(CssValue::RawTokens(_))
            | SubstOutcome::Invalid
            | SubstOutcome::Missing(_) => None,
            SubstOutcome::Value(v) => Some(v),
        }
    }

    /// 静态模式 `direction` 优先求值（支持 `ltr`/`rtl`、CSS-wide 关键字与 `var()`）。
    pub(crate) fn resolve_direction_static(
        &self,
        cands: &[RawCandidate],
        inherited: &Inherited,
        has_parent: bool,
        env: &Environment,
        _record_trace: bool,
    ) -> Result<(CascadeDirection, bool, Option<PropertyTrace>), ResolveError> {
        if cands.is_empty() {
            return Ok((inherited.direction, false, None));
        }
        let order = super::sort_util::sorted_indices_by_cascade_key(cands, |c| c.key);
        let strict_missing = StrictMissing::from_env(env);
        let mut max_ll: Option<u32> = None;
        for &idx in order.iter().rev() {
            let c = &cands[idx];
            if max_ll.is_some_and(|lim| c.logical_layer >= lim) {
                continue;
            }
            let raw_val = c.decl.value.to_css_value_cow();
            let resolved = if c.decl.value.has_var_or_attr() {
                self.substitute_standard_value(&raw_val, strict_missing)?
            } else {
                Some(raw_val.into_owned())
            };
            let Some(v) = resolved else {
                continue;
            };
            match v {
                CssValue::Wide(CssWideKeyword::RevertLayer) => {
                    max_ll = Some(c.logical_layer);
                    continue;
                }
                CssValue::Wide(CssWideKeyword::Revert) => {
                    return Ok((inherited.direction, false, None));
                }
                CssValue::Wide(CssWideKeyword::Initial) => {
                    return Ok((CascadeDirection::Ltr, true, None));
                }
                CssValue::Wide(CssWideKeyword::Inherit | CssWideKeyword::Unset) => {
                    return Ok((
                        if has_parent {
                            inherited.direction
                        } else {
                            CascadeDirection::Ltr
                        },
                        true,
                        None,
                    ));
                }
                CssValue::Ident(ref s) if s.eq_ignore_ascii_case("ltr") => {
                    return Ok((CascadeDirection::Ltr, true, None));
                }
                CssValue::Ident(ref s) if s.eq_ignore_ascii_case("rtl") => {
                    return Ok((CascadeDirection::Rtl, true, None));
                }
                _ => return Ok((inherited.direction, false, None)),
            }
        }
        Ok((inherited.direction, false, None))
    }

    /// 将最终自定义属性提交到 [`ComputedStyle`] 并维护 `overridden_theme_vars` / `static_custom_ast` 传播。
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
            if let Some(causes) = self.inherited.missing_theme_causes() {
                style.cssom_mut().missing_theme_causes = Some(Arc::clone(causes));
            }
            return;
        }

        let mut overridden_mask = if self.facts.is_root() {
            ThemeVarMask::EMPTY
        } else {
            self.inherited.overridden_theme_vars
        };
        let eff_theme_id = if self.facts.is_root() {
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
        for &id in self.slots.keys() {
            if let Some(slot) = theme_var_slot_from_name(id.as_str()) {
                overridden_mask.insert(slot);
            }
        }

        let mut custom_map: BTreeMap<CustomPropId, CustomPropValue> = self
            .delta_base
            .map(|base| base.values.clone())
            .unwrap_or_default();
        let mut non_inherited_slots: BTreeMap<CustomPropId, CustomPropValue> = BTreeMap::new();
        let mut ast_map: BTreeMap<CustomPropId, CssValue> = if !self.facts.is_root() {
            self.inherited
                .static_custom_ast()
                .map(|m| (**m).clone())
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let mut missing_map: BTreeMap<CustomPropId, String> = if !self.facts.is_root() {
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
            let is_non_inherited = self.prop_defs.get(&id).is_some_and(|d| !d.inherits);
            if is_non_inherited {
                non_inherited_slots.insert(id, raw_val.clone());
                custom_map.remove(&id);
                ast_map.remove(&id);
                missing_map.remove(&id);
            } else {
                custom_map.insert(id, raw_val.clone());
                if let Some(m) = self.missing_theme_causes.get(&id) {
                    missing_map.insert(id, m.clone());
                } else {
                    missing_map.remove(&id);
                }
                match self.slots.get(&id) {
                    Some(StaticSlot::Valid(v)) => {
                        let same_as_theme = self
                            .env
                            .theme_vars
                            .typed_entry(id)
                            .is_some_and(|e| e.reduced_value == *v);
                        if same_as_theme {
                            ast_map.remove(&id);
                        } else {
                            ast_map.insert(id, v.clone());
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
        style.slots = (!non_inherited_slots.is_empty()).then(|| {
            Arc::new(RegisteredProps {
                values: non_inherited_slots,
            })
        });
        if eff_theme_id != 0 || !overridden_mask.is_empty() || !ast_map.is_empty() {
            let prop = style.prop_state_mut();
            prop.overridden_theme_vars = overridden_mask;
            prop.theme_cache_id = eff_theme_id;
            prop.static_custom_ast = (!ast_map.is_empty()).then(|| Arc::new(ast_map));
        }
        if !missing_map.is_empty() {
            style.cssom_mut().missing_theme_causes = Some(Arc::new(missing_map));
        }
    }
}

/// 统一单源 AST `var()` 代换器（自定义属性、标准属性与关键帧共用）。
fn subst_ast_val<F>(
    val: &CssValue,
    for_standard: bool,
    depth: usize,
    remaining_steps: &mut usize,
    nodes: &mut usize,
    lookup: &mut F,
) -> SubstOutcome<CssValue>
where
    F: FnMut(&str, usize, &mut usize) -> StaticVarLookup,
{
    if depth > MAX_VAR_DEPTH || *remaining_steps == 0 {
        return SubstOutcome::Invalid;
    }
    *nodes = nodes.saturating_add(1);
    if *nodes > MAX_STATIC_AST_NODES {
        return SubstOutcome::Invalid;
    }
    match val {
        CssValue::Var { name, fallback, .. } => {
            *remaining_steps = remaining_steps.saturating_sub(1);
            match lookup(name, depth + 1, remaining_steps) {
                StaticVarLookup::Valid(v) => SubstOutcome::Value(v),
                StaticVarLookup::Aborted => SubstOutcome::Invalid,
                StaticVarLookup::Missing(missing) => {
                    if let Some(fb) = fallback.as_deref() {
                        subst_ast_val(fb, for_standard, depth + 1, remaining_steps, nodes, lookup)
                    } else {
                        SubstOutcome::Missing(missing)
                    }
                }
                StaticVarLookup::GuaranteedInvalid => {
                    if let Some(fb) = fallback.as_deref() {
                        subst_ast_val(fb, for_standard, depth + 1, remaining_steps, nodes, lookup)
                    } else {
                        SubstOutcome::Invalid
                    }
                }
            }
        }
        CssValue::Calc(expr) => match subst_ast_calc(
            expr,
            for_standard,
            depth + 1,
            remaining_steps,
            nodes,
            lookup,
        ) {
            SubstOutcome::Value(c) => SubstOutcome::Value(CssValue::Calc(c)),
            SubstOutcome::Invalid => SubstOutcome::Invalid,
            SubstOutcome::Missing(m) => SubstOutcome::Missing(m),
        },
        CssValue::List { separator, items } => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let sub = match subst_ast_val(
                    item,
                    for_standard,
                    depth + 1,
                    remaining_steps,
                    nodes,
                    lookup,
                ) {
                    SubstOutcome::Value(v) => v,
                    other => return other,
                };
                if for_standard && matches!(sub, CssValue::Wide(_)) && items.len() > 1 {
                    return SubstOutcome::Invalid;
                }
                if push_spliced_list_item(&mut out, *separator, &sub, for_standard).is_none() {
                    return SubstOutcome::Invalid;
                }
            }
            SubstOutcome::Value(finalize_list(*separator, out))
        }
        CssValue::Function { name, args } => {
            let mut out = Vec::with_capacity(args.len());
            for arg in args {
                let sub = match subst_ast_val(
                    arg,
                    for_standard,
                    depth + 1,
                    remaining_steps,
                    nodes,
                    lookup,
                ) {
                    SubstOutcome::Value(v) => v,
                    other => return other,
                };
                if for_standard && matches!(sub, CssValue::Wide(_)) {
                    return SubstOutcome::Invalid;
                }
                push_spliced_fn_arg(&mut out, &sub);
            }
            SubstOutcome::Value(CssValue::Function {
                name: name.clone(),
                args: out,
            })
        }
        CssValue::Color(c) => {
            match subst_ast_color(c, for_standard, depth + 1, remaining_steps, nodes, lookup) {
                SubstOutcome::Value(nc) => SubstOutcome::Value(CssValue::Color(nc)),
                SubstOutcome::Invalid => SubstOutcome::Invalid,
                SubstOutcome::Missing(m) => SubstOutcome::Missing(m),
            }
        }
        CssValue::ParenBlock(inner) => match subst_ast_val(
            inner,
            for_standard,
            depth + 1,
            remaining_steps,
            nodes,
            lookup,
        ) {
            SubstOutcome::Value(v) => SubstOutcome::Value(CssValue::ParenBlock(Box::new(v))),
            other => other,
        },
        CssValue::BracketBlock(inner) => match subst_ast_val(
            inner,
            for_standard,
            depth + 1,
            remaining_steps,
            nodes,
            lookup,
        ) {
            SubstOutcome::Value(v) => SubstOutcome::Value(CssValue::BracketBlock(Box::new(v))),
            other => other,
        },
        other => SubstOutcome::Value(other.clone()),
    }
}

fn subst_ast_color<F>(
    color: &CssColor,
    for_standard: bool,
    depth: usize,
    remaining_steps: &mut usize,
    nodes: &mut usize,
    lookup: &mut F,
) -> SubstOutcome<CssColor>
where
    F: FnMut(&str, usize, &mut usize) -> StaticVarLookup,
{
    macro_rules! eval_v {
        ($v:expr) => {
            match subst_ast_val($v, for_standard, depth, remaining_steps, nodes, lookup) {
                SubstOutcome::Value(v) => v,
                SubstOutcome::Invalid => return SubstOutcome::Invalid,
                SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
            }
        };
    }
    macro_rules! eval_opt_box {
        ($opt:expr) => {
            match $opt.as_deref() {
                Some(a) => Some(Box::new(eval_v!(a))),
                None => None,
            }
        };
    }
    match color {
        CssColor::Rgb { r, g, b, alpha } => SubstOutcome::Value(CssColor::Rgb {
            r: Box::new(eval_v!(r)),
            g: Box::new(eval_v!(g)),
            b: Box::new(eval_v!(b)),
            alpha: eval_opt_box!(alpha),
        }),
        CssColor::Hsl {
            h,
            s,
            l,
            alpha,
            legacy_comma,
        } => SubstOutcome::Value(CssColor::Hsl {
            h: Box::new(eval_v!(h)),
            s: Box::new(eval_v!(s)),
            l: Box::new(eval_v!(l)),
            alpha: eval_opt_box!(alpha),
            legacy_comma: *legacy_comma,
        }),
        CssColor::Oklch { l, c, h, alpha } => SubstOutcome::Value(CssColor::Oklch {
            l: Box::new(eval_v!(l)),
            c: Box::new(eval_v!(c)),
            h: Box::new(eval_v!(h)),
            alpha: eval_opt_box!(alpha),
        }),
        CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        } => {
            let lc = eval_v!(&left.color);
            let lp = match left.percentage.as_ref() {
                Some(p) => Some(eval_v!(p)),
                None => None,
            };
            let rc = eval_v!(&right.color);
            let rp = match right.percentage.as_ref() {
                Some(p) => Some(eval_v!(p)),
                None => None,
            };
            SubstOutcome::Value(CssColor::ColorMix {
                space: *space,
                hue_method: *hue_method,
                left: Box::new(ColorMixStop {
                    color: lc,
                    percentage: lp,
                }),
                right: Box::new(ColorMixStop {
                    color: rc,
                    percentage: rp,
                }),
            })
        }
        other => SubstOutcome::Value(other.clone()),
    }
}

fn subst_ast_calc<F>(
    expr: &CalcExpr,
    for_standard: bool,
    depth: usize,
    remaining_steps: &mut usize,
    nodes: &mut usize,
    lookup: &mut F,
) -> SubstOutcome<CalcExpr>
where
    F: FnMut(&str, usize, &mut usize) -> StaticVarLookup,
{
    if depth > MAX_VAR_DEPTH || *remaining_steps == 0 {
        return SubstOutcome::Invalid;
    }
    *nodes = nodes.saturating_add(1);
    if *nodes > MAX_STATIC_AST_NODES {
        return SubstOutcome::Invalid;
    }
    macro_rules! eval_c {
        ($e:expr) => {
            match subst_ast_calc($e, for_standard, depth + 1, remaining_steps, nodes, lookup) {
                SubstOutcome::Value(c) => c,
                SubstOutcome::Invalid => return SubstOutcome::Invalid,
                SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
            }
        };
    }
    match expr {
        CalcExpr::Var { name, fallback, .. } => {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let resolved = match lookup(name, depth + 1, remaining_steps) {
                StaticVarLookup::Valid(v) => v,
                StaticVarLookup::Aborted => return SubstOutcome::Invalid,
                StaticVarLookup::Missing(missing) => {
                    let Some(fb) = fallback.as_deref() else {
                        return SubstOutcome::Missing(missing);
                    };
                    match subst_ast_val(fb, for_standard, depth + 1, remaining_steps, nodes, lookup)
                    {
                        SubstOutcome::Value(v) => v,
                        SubstOutcome::Invalid => return SubstOutcome::Invalid,
                        SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
                    }
                }
                StaticVarLookup::GuaranteedInvalid => {
                    let Some(fb) = fallback.as_deref() else {
                        return SubstOutcome::Invalid;
                    };
                    match subst_ast_val(fb, for_standard, depth + 1, remaining_steps, nodes, lookup)
                    {
                        SubstOutcome::Value(v) => v,
                        SubstOutcome::Invalid => return SubstOutcome::Invalid,
                        SubstOutcome::Missing(m) => return SubstOutcome::Missing(m),
                    }
                }
            };
            match css_value_to_calc_expr(&resolved) {
                Some(c) => SubstOutcome::Value(c),
                None => SubstOutcome::Invalid,
            }
        }
        CalcExpr::Neg(a) => SubstOutcome::Value(CalcExpr::Neg(Box::new(eval_c!(a)))),
        CalcExpr::Add(a, b) => {
            SubstOutcome::Value(CalcExpr::Add(Box::new(eval_c!(a)), Box::new(eval_c!(b))))
        }
        CalcExpr::Sub(a, b) => {
            SubstOutcome::Value(CalcExpr::Sub(Box::new(eval_c!(a)), Box::new(eval_c!(b))))
        }
        CalcExpr::Mul(a, b) => {
            SubstOutcome::Value(CalcExpr::Mul(Box::new(eval_c!(a)), Box::new(eval_c!(b))))
        }
        CalcExpr::Div(a, b) => {
            SubstOutcome::Value(CalcExpr::Div(Box::new(eval_c!(a)), Box::new(eval_c!(b))))
        }
        CalcExpr::Min(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                out.push(eval_c!(it));
            }
            SubstOutcome::Value(CalcExpr::Min(out))
        }
        CalcExpr::Max(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                out.push(eval_c!(it));
            }
            SubstOutcome::Value(CalcExpr::Max(out))
        }
        CalcExpr::Clamp(a, b, c) => SubstOutcome::Value(CalcExpr::Clamp(
            Box::new(eval_c!(a)),
            Box::new(eval_c!(b)),
            Box::new(eval_c!(c)),
        )),
        CalcExpr::MathFn { name, args } => {
            let mut out = Vec::with_capacity(args.len());
            for arg in args {
                match arg {
                    CalcMathArg::Expr(e) => out.push(CalcMathArg::Expr(eval_c!(e))),
                    CalcMathArg::Keyword(k) => out.push(CalcMathArg::Keyword(k.clone())),
                }
            }
            SubstOutcome::Value(CalcExpr::MathFn {
                name: name.clone(),
                args: out,
            })
        }
        other => SubstOutcome::Value(other.clone()),
    }
}

fn push_spliced_list_item(
    out: &mut Vec<CssValue>,
    sep: ListSeparator,
    val: &CssValue,
    for_standard: bool,
) -> Option<()> {
    match val {
        CssValue::Empty => {
            if sep == ListSeparator::Space {
                return Some(());
            }
            if for_standard {
                return None;
            }
            Some(())
        }
        CssValue::List {
            separator: inner_sep,
            items,
        } if *inner_sep == sep => {
            for it in items {
                push_spliced_list_item(out, sep, it, for_standard)?;
            }
            Some(())
        }
        other => {
            out.push(other.clone());
            Some(())
        }
    }
}

fn push_spliced_fn_arg(out: &mut Vec<CssValue>, val: &CssValue) {
    match val {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => {
            for it in items {
                push_spliced_fn_arg(out, it);
            }
        }
        other => out.push(other.clone()),
    }
}

fn finalize_list(sep: ListSeparator, mut items: Vec<CssValue>) -> CssValue {
    match items.len() {
        0 => CssValue::Empty,
        1 => items.pop().expect("len == 1"),
        _ => CssValue::List {
            separator: sep,
            items,
        },
    }
}

fn css_value_to_calc_expr(val: &CssValue) -> Option<CalcExpr> {
    match val {
        CssValue::Number(v) => Some(CalcExpr::Number(*v)),
        CssValue::Percentage(v) => Some(CalcExpr::Percentage(*v)),
        CssValue::Dimension { value, unit } => Some(CalcExpr::Dimension {
            value: *value,
            unit: unit.clone(),
        }),
        CssValue::Calc(expr) => Some(expr.clone()),
        _ => None,
    }
}

#[cfg(not(feature = "runtime-css"))]
fn lookup_keyframe_var(
    name: &str,
    base_style: &ComputedStyle,
    env: &Environment,
) -> Option<CssValue> {
    let id = CustomPropId::lookup_existing(name)?;
    if let Some(val) = base_style.slots.as_deref().and_then(|s| s.values.get(&id)) {
        return val.as_valid().and_then(parse_static_css_value);
    }
    if let Some(ast) = base_style.static_custom_ast().and_then(|m| m.get(&id)) {
        return Some(ast.clone());
    }
    if let Some(val) = base_style.custom.as_deref().and_then(|c| c.values.get(&id)) {
        return match val {
            CustomPropValue::Valid(s) => {
                if let Some(entry) = env.theme_vars.typed_entry(id)
                    && entry.reduced_raw == *s
                {
                    return Some(entry.reduced_value.clone());
                }
                parse_static_css_value(s)
            }
            CustomPropValue::GuaranteedInvalid => None,
        };
    }
    if let Some(entry) = env.theme_vars.typed_entry(id) {
        return Some(entry.reduced_value.clone());
    }
    env.theme_vars.get(id).and_then(parse_static_css_value)
}
