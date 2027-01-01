//! 纯静态模式（`not(feature = "runtime-css")`）的零解析 AST 级 `var()` / `attr()` 求值引擎。
//!
//! 全程不链接也不调用 `zenui-css-value-parse`：
//! - 内置 145 个主题变量直接经 [`ThemeVars::typed_entry`] 借用编译期类型化 `CssValue`（O(1)），
//!   并在 `Theme::set_custom_var` / `:root` 覆写上游依赖时经符号 AST 动态重算；
//! - 支持孤立/分离根节点（`!inherited.from_parent`）虚拟根主题继承与非继承 `@property` 隔离；
//! - 采用确定性固定点归约 + [`super::sort_util::tarjan_cyclic_nodes`] SCC 循环检测；
//! - 单源复用 [`super::property_syntax::validate_syntax_value_ast`] 校验已注册 `@property` 与
//!   `em`/`lh`/`light-dark()` 延迟定稿，并与 `runtime-css` 保持完全一致的 `direction` 与 `attr()` 语义。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css_ir::value::{CssValue, CssWideKeyword};

use super::calc_eval::CalcContext;
use super::capability::CapabilityProfile;
use super::color_eval::ColorEvalCtx;
use super::computed::{ComputedStyle, CustomPropValue, CustomProps, Inherited};
use super::facts::{Environment, Facts, ResolveError};
use super::property::CustomPropId;
use super::property_syntax::validate_syntax_value_ast;
#[cfg(not(feature = "runtime-css"))]
use super::property_syntax::{
    ast_contains_font_relative_unit, ast_contains_lh_unit, ast_contains_light_dark_fn,
    ast_contains_rlh_unit, ast_contains_root_font_relative_unit,
};
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_EXPANDED_BYTES, RawCandidate};
use super::resolve_reset::{
    compute_used_color_scheme, effective_system_colors, parent_evaluated_color,
};
use super::resolve_var_static_eval::{
    StaticSubstCtx, StaticVarLookup, SubstOutcome, collect_active_pending_var_deps,
};
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::shorthand::serialize_css_value_raw;
use super::sort_util::tarjan_cyclic_nodes;
use super::static_value_parse::parse_static_css_value;
use super::theme_palette::{ThemeVarMask, theme_var_slot_from_name};
use super::value::Value;

#[derive(Clone)]
pub(super) enum StaticSlot {
    Pending {
        ast: CssValue,
        raw: Option<String>,
        from_theme: bool,
    },
    Valid {
        val: CssValue,
        raw: Option<String>,
        tainted: bool,
    },
    GuaranteedInvalid,
}

#[cfg_attr(feature = "runtime-css", allow(dead_code))]
#[derive(Clone)]
struct TypedSource {
    ast: CssValue,
    raw: String,
    tainted: bool,
}

/// 纯静态模式下的自定义属性与 `var()`/`attr()` 求值器（零 `zenui-css-value-parse` 依赖）。
pub(crate) struct StaticCustomResolver<'a> {
    pub(super) prop_defs: &'a BTreeMap<CustomPropId, RegisteredProperty>,
    prop_initial_asts: &'a BTreeMap<CustomPropId, Arc<CssValue>>,
    pub(super) raw_custom: &'a BTreeMap<CustomPropId, Vec<RawCandidate>>,
    pub(super) sheet_theme_defaults: &'a BTreeMap<CustomPropId, &'a str>,
    sheet_theme_defaults_ast: &'a BTreeMap<CustomPropId, &'a CssValue>,
    pub(super) ephemeral_custom_props: &'a BTreeMap<CustomPropId, &'a str>,
    pub(super) facts: &'a Facts,
    pub(super) inherited: &'a Inherited,
    parent_style: Option<&'a ComputedStyle>,
    pub(super) env: &'a Environment,
    pub(super) slots: BTreeMap<CustomPropId, StaticSlot>,
    pub(super) resolved_raw: BTreeMap<CustomPropId, CustomPropValue>,
    pub(super) missing_theme_causes: BTreeMap<CustomPropId, String>,
    pub(super) sheet_default_only: BTreeSet<CustomPropId>,
    #[cfg_attr(feature = "runtime-css", allow(dead_code))]
    typed_sources: BTreeMap<CustomPropId, TypedSource>,
    #[cfg_attr(feature = "runtime-css", allow(dead_code))]
    deferred_color_scheme: BTreeSet<CustomPropId>,
    #[cfg_attr(feature = "runtime-css", allow(dead_code))]
    deferred_font_rel: BTreeSet<CustomPropId>,
    #[cfg_attr(feature = "runtime-css", allow(dead_code))]
    deferred_lh_rel: BTreeSet<CustomPropId>,
    pub(super) fast_inherited_only: bool,
    pub(super) fast_root_theme_only: bool,
    pub(super) delta_base: Option<&'a Arc<CustomProps>>,
    pub(super) delta_from_inherited: bool,
    pub(super) root_overrides_derived_dep: bool,
    revision: u64,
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
        let is_virtual_root = facts.is_root() || !inherited.from_parent;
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
        let fast_root_theme_only = is_virtual_root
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
        } else if is_virtual_root
            && !root_overrides_derived_dep
            && env.theme_vars.is_pure_literal()
            && (facts.is_root() || prop_defs.is_empty())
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
            typed_sources: BTreeMap::new(),
            deferred_color_scheme: BTreeSet::new(),
            deferred_font_rel: BTreeSet::new(),
            deferred_lh_rel: BTreeSet::new(),
            fast_inherited_only,
            fast_root_theme_only,
            delta_base,
            delta_from_inherited,
            root_overrides_derived_dep,
            revision: 0,
        }
    }

    #[inline]
    pub(crate) const fn revision(&self) -> u64 {
        self.revision
    }

    #[inline]
    fn is_virtual_root(&self) -> bool {
        self.facts.is_root() || !self.inherited.from_parent
    }

    #[inline]
    pub(super) fn is_full_cascade(&self) -> bool {
        self.env.capability.profile() == CapabilityProfile::FullCascade
    }

    fn bootstrap_calc_and_color_ctx(&self) -> (CalcContext, ColorEvalCtx) {
        let root_fs_px = self.inherited.root_font_size_px.map_or_else(
            || self.env.scaled_root_font_size().to_f64_px(),
            super::types::MathF64::to_f64,
        );
        let root_lh_px = self
            .inherited
            .root_line_height_px
            .map_or(root_fs_px * 1.2, super::types::MathF64::to_f64);
        let elem_fs_px = self.inherited.font_size.to_f64_px();
        let elem_lh_px = super::calc_eval::computed_line_height_px(
            self.inherited.line_height,
            self.inherited.line_height_exact(),
            elem_fs_px,
        );
        let calc = CalcContext {
            root_font_size_px: root_fs_px,
            elem_font_size_px: elem_fs_px,
            root_line_height_px: root_lh_px,
            elem_line_height_px: elem_lh_px,
            viewport_width_px: self.env.viewport_width.to_f64_px(),
            viewport_height_px: self.env.viewport_height.to_f64_px(),
            container_width_px: Some(self.env.viewport_width.to_f64_px()),
            container_height_px: Some(self.env.viewport_height.to_f64_px()),
            cq_w_is_viewport_fallback: true,
            cq_h_is_viewport_fallback: true,
            track_viewport_use: true,
            text_scale: self.env.text_scale.to_f64(),
            scale_absolute_lengths: false,
            percent_basis_px: None,
        };
        let scheme = compute_used_color_scheme(
            self.inherited.color_scheme.as_deref(),
            self.env.color_scheme,
        );
        let color_ctx = ColorEvalCtx {
            current_color: parent_evaluated_color(self.inherited, self.env, scheme),
            system_colors: effective_system_colors(self.env, scheme),
            used_color_scheme: scheme,
            calc,
        };
        (calc, color_ctx)
    }

    fn seed_theme_var_into_slot(&mut self, id: CustomPropId) -> bool {
        if let Some(entry) = self.env.theme_vars.typed_entry(id) {
            if let Some((r_raw, r_val)) = entry.reduced_pair() {
                self.slots.insert(
                    id,
                    StaticSlot::Pending {
                        ast: r_val.clone(),
                        raw: Some(r_raw.to_owned()),
                        from_theme: true,
                    },
                );
            } else {
                self.slots.insert(
                    id,
                    StaticSlot::Pending {
                        ast: entry.symbolic.clone(),
                        raw: None,
                        from_theme: true,
                    },
                );
            }
            return true;
        }
        if let Some(raw) = self.env.theme_vars.get(id) {
            if let Some(ast) = parse_static_css_value(raw) {
                self.slots.insert(
                    id,
                    StaticSlot::Pending {
                        ast,
                        raw: Some(raw.to_owned()),
                        from_theme: true,
                    },
                );
            } else {
                self.slots.insert(id, StaticSlot::GuaranteedInvalid);
            }
            return true;
        }
        false
    }

    pub(crate) fn resolve_all(&mut self) -> Result<(), ResolveError> {
        if self.fast_root_theme_only || self.fast_inherited_only {
            return Ok(());
        }

        // 1. `:root` 或孤立/分离虚拟根节点装载主题变量（不预写 `resolved_raw`，避免覆写后过期）。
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
                        self.slots.insert(
                            id,
                            StaticSlot::Pending {
                                ast: entry.symbolic.clone(),
                                raw: None,
                                from_theme: true,
                            },
                        );
                    }
                }
            }
        }
        if self.is_virtual_root() && self.delta_base.is_none() {
            for (id, raw) in self.env.theme_vars.iter() {
                if self.slots.contains_key(&id) {
                    continue;
                }
                // 非根虚拟节点不继承 `inherits: false` 的已注册 `@property` 主题值。
                if !self.facts.is_root() && self.prop_defs.get(&id).is_some_and(|d| !d.inherits) {
                    continue;
                }
                if let Some(entry) = self.env.theme_vars.typed_entry(id) {
                    if let Some((r_raw, r_val)) = entry.reduced_pair() {
                        let needs_typed_check = self
                            .prop_defs
                            .get(&id)
                            .is_some_and(|d| d.syntax != PropertySyntax::Universal);
                        if needs_typed_check {
                            self.slots.insert(
                                id,
                                StaticSlot::Pending {
                                    ast: r_val.clone(),
                                    raw: Some(r_raw.to_owned()),
                                    from_theme: true,
                                },
                            );
                        } else {
                            self.slots.insert(
                                id,
                                StaticSlot::Valid {
                                    val: r_val.clone(),
                                    raw: Some(r_raw.to_owned()),
                                    tainted: false,
                                },
                            );
                        }
                    } else {
                        self.slots.insert(
                            id,
                            StaticSlot::Pending {
                                ast: entry.symbolic.clone(),
                                raw: None,
                                from_theme: true,
                            },
                        );
                    }
                } else if let Some(ast) = parse_static_css_value(raw) {
                    self.slots.insert(
                        id,
                        StaticSlot::Pending {
                            ast,
                            raw: Some(raw.to_owned()),
                            from_theme: true,
                        },
                    );
                } else {
                    self.slots.insert(id, StaticSlot::GuaranteedInvalid);
                }
            }
        }

        // 2. 注入 `@property` 初始值与 `inherits: false` 重置语义（不压过 `:root` 的主题层声明）。
        let prop_ids: Vec<CustomPropId> = self.prop_defs.keys().copied().collect();
        for id in prop_ids {
            let def = &self.prop_defs[&id];
            let has_root_theme = self.facts.is_root() && self.env.theme_vars.get(id).is_some();
            if has_root_theme {
                if !self.slots.contains_key(&id) {
                    self.seed_theme_var_into_slot(id);
                }
                continue;
            }
            let has_virtual_theme = !self.facts.is_root()
                && !self.inherited.from_parent
                && def.inherits
                && self.env.theme_vars.get(id).is_some();
            if has_virtual_theme {
                if !self.slots.contains_key(&id) {
                    self.seed_theme_var_into_slot(id);
                }
                continue;
            }
            if (!def.inherits || self.facts.is_root() || !self.has_inherited_var(id))
                && !self.slots.contains_key(&id)
            {
                self.apply_initial_slot(id);
            } else if def.inherits
                && self.has_inherited_var(id)
                && !self.slots.contains_key(&id)
                && let Some((ast, raw)) = self.lookup_inherited_ast_and_raw(id)
            {
                // 继承自父级的已注册 `@property` 需在子元素作用域进入 `style.slots` 与 `inherited_registered`。
                self.slots.insert(
                    id,
                    StaticSlot::Pending {
                        ast,
                        raw,
                        from_theme: false,
                    },
                );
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
                self.slots.insert(
                    id,
                    StaticSlot::Pending {
                        ast: ast.clone(),
                        raw: Some(raw.to_owned()),
                        from_theme: true,
                    },
                );
            } else if let Some(ast) = parse_static_css_value(raw) {
                self.slots.insert(
                    id,
                    StaticSlot::Pending {
                        ast,
                        raw: Some(raw.to_owned()),
                        from_theme: true,
                    },
                );
            } else {
                self.slots.insert(id, StaticSlot::GuaranteedInvalid);
            }
        }

        // 4. 注入本元素命中规则的自定义属性胜出候选（按 CascadeKey 决胜并支持 revert / revert-layer）。
        let custom_ids: Vec<CustomPropId> = self.raw_custom.keys().copied().collect();
        let mut author_won_or_reverted: BTreeSet<CustomPropId> = BTreeSet::new();
        for id in custom_ids {
            let cands = &self.raw_custom[&id];
            let order = super::sort_util::sorted_indices_by_cascade_key(cands, |c| c.key);
            let mut max_ll: Option<u32> = None;
            let mut winner: Option<&RawCandidate> = None;
            let mut reverted_all = false;
            let mut saw_revert_layer = false;
            for &idx in order.iter().rev() {
                let c = &cands[idx];
                if max_ll.is_some_and(|lim| c.logical_layer >= lim) {
                    continue;
                }
                match c.decl.value {
                    Value::Wide(kw) => match kw.to_css() {
                        CssWideKeyword::RevertLayer => {
                            saw_revert_layer = true;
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
                author_won_or_reverted.insert(id);
                if self.facts.is_root() {
                    self.apply_initial_slot(id);
                } else {
                    self.apply_unset_slot(id);
                }
                continue;
            }
            let Some(win) = winner else {
                if saw_revert_layer {
                    // `revert-layer` 落出全部作者层：`:root` 可回落至 `@layer theme` 主题表，非根按 `unset`。
                    if self.facts.is_root() {
                        if !self.seed_theme_var_into_slot(id) {
                            self.apply_initial_slot(id);
                        }
                    } else {
                        self.apply_unset_slot(id);
                    }
                }
                continue;
            };
            author_won_or_reverted.insert(id);
            match win.decl.value {
                Value::Empty => {
                    let is_typed = self
                        .prop_defs
                        .get(&id)
                        .is_some_and(|d| d.syntax != PropertySyntax::Universal);
                    if is_typed {
                        self.apply_unset_slot(id);
                    } else {
                        self.slots.insert(
                            id,
                            StaticSlot::Valid {
                                val: CssValue::Empty,
                                raw: Some(String::new()),
                                tainted: false,
                            },
                        );
                    }
                }
                Value::Wide(kw) => match kw.to_css() {
                    CssWideKeyword::Initial => self.apply_initial_slot(id),
                    CssWideKeyword::Inherit => self.apply_inherited_slot(id),
                    CssWideKeyword::Unset
                    | CssWideKeyword::Revert
                    | CssWideKeyword::RevertLayer => self.apply_unset_slot(id),
                },
                _ => {
                    let ast = win.decl.value.to_css_value_cow().into_owned();
                    let orig_raw = win
                        .decl
                        .value
                        .author_custom_text()
                        .or_else(|| win.decl.value.raw_var_text());
                    self.slots.insert(
                        id,
                        StaticSlot::Pending {
                            ast,
                            raw: orig_raw,
                            from_theme: false,
                        },
                    );
                }
            }
        }

        // 5. 注入动画帧级临时自定义属性（仅在无作者胜出候选且未 `revert` 时生效，与 `resolve_custom` 一致）。
        for (&id, &raw) in self.ephemeral_custom_props {
            if author_won_or_reverted.contains(&id) {
                continue;
            }
            if let Some(ast) = parse_static_css_value(raw) {
                self.slots.insert(
                    id,
                    StaticSlot::Pending {
                        ast,
                        raw: Some(raw.to_owned()),
                        from_theme: false,
                    },
                );
            } else {
                self.slots.insert(id, StaticSlot::GuaranteedInvalid);
            }
        }

        // 6. 确定性固定点拓扑归约 + Tarjan SCC 循环检测 + 已注册 `@property` 语法校验。
        self.run_static_fixpoint()?;

        // 7. 统一序列化最终槽位到 `resolved_raw`（单点写入，绝不残留 Step 1 过期值）。
        self.rebuild_resolved_raw();
        Ok(())
    }

    fn run_static_fixpoint(&mut self) -> Result<(), ResolveError> {
        let mut pending_set: BTreeSet<CustomPropId> = self
            .slots
            .iter()
            .filter_map(|(&id, st)| matches!(st, StaticSlot::Pending { .. }).then_some(id))
            .collect();
        if pending_set.is_empty() {
            return Ok(());
        }
        let (boot_calc, boot_color) = self.bootstrap_calc_and_color_ctx();
        let full_cascade = self.is_full_cascade();

        while !pending_set.is_empty() {
            let mut ready = Vec::new();
            for &id in &pending_set {
                let Some(StaticSlot::Pending { ast, .. }) = self.slots.get(&id) else {
                    continue;
                };
                let deps = collect_active_pending_var_deps(ast, &pending_set, &|dep_id| {
                    self.is_valid_non_pending_var(dep_id)
                });
                if deps.is_empty() {
                    ready.push(id);
                }
            }

            if !ready.is_empty() {
                for id in ready {
                    pending_set.remove(&id);
                    let Some(StaticSlot::Pending {
                        ast,
                        raw,
                        from_theme,
                    }) = self.slots.get(&id).cloned()
                    else {
                        continue;
                    };
                    let has_subst = super::value::css_value_contains_var(&ast)
                        || super::value::css_value_contains_attr(&ast);
                    let outcome = if !has_subst {
                        SubstOutcome::Value {
                            val: ast,
                            raw,
                            tainted: false,
                        }
                    } else {
                        let mut ctx = StaticSubstCtx::new(
                            self.facts,
                            full_cascade,
                            false,
                            MAX_SUBST_STEPS,
                            |name| self.lookup_var_for_custom_step(name, from_theme),
                        );
                        ctx.subst_val(&ast, 0)
                    };
                    match outcome {
                        SubstOutcome::Value { val, raw, tainted } => {
                            self.finish_evaluated_slot(
                                id,
                                val,
                                raw,
                                tainted,
                                &boot_calc,
                                &boot_color,
                            );
                        }
                        SubstOutcome::Missing(missing) => {
                            if !from_theme && self.env.is_strict_missing_var(&missing) {
                                return Err(ResolveError::MissingThemeToken { name: missing });
                            }
                            if self.env.is_strict_missing_var(&missing) {
                                self.missing_theme_causes.insert(id, missing.clone());
                            }
                            self.finish_failed_custom_slot(id);
                        }
                        SubstOutcome::Invalid | SubstOutcome::CycleAttr(_) => {
                            self.finish_failed_custom_slot(id);
                        }
                    }
                }
                continue;
            }

            // 无就绪节点 => 剩余 Pending 集合中必含环：按确定性升序构建邻接表并运行 Tarjan SCC。
            let pending_ids: Vec<CustomPropId> = pending_set.iter().copied().collect();
            let mut adj: Vec<Vec<usize>> = vec![Vec::new(); pending_ids.len()];
            for (u, &id) in pending_ids.iter().enumerate() {
                if let Some(StaticSlot::Pending { ast, .. }) = self.slots.get(&id) {
                    let deps = collect_active_pending_var_deps(ast, &pending_set, &|dep_id| {
                        self.is_valid_non_pending_var(dep_id)
                    });
                    for dep_id in deps {
                        if let Ok(v) = pending_ids.binary_search(&dep_id) {
                            adj[u].push(v);
                        }
                    }
                }
            }
            let cyclic_indices = tarjan_cyclic_nodes(&adj);
            if cyclic_indices.is_empty() {
                for id in pending_ids {
                    pending_set.remove(&id);
                    self.finish_failed_custom_slot(id);
                }
                break;
            }
            for idx in cyclic_indices {
                let id = pending_ids[idx];
                pending_set.remove(&id);
                self.finish_failed_custom_slot(id);
            }
        }
        Ok(())
    }

    fn finish_evaluated_slot(
        &mut self,
        id: CustomPropId,
        val: CssValue,
        raw_opt: Option<String>,
        tainted: bool,
        calc_ctx: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) {
        if let CssValue::Wide(kw) = val {
            match kw {
                CssWideKeyword::Initial => self.apply_initial_slot(id),
                CssWideKeyword::Inherit => self.apply_inherited_slot(id),
                CssWideKeyword::Unset => self.apply_unset_slot(id),
                CssWideKeyword::Revert => {
                    if self.facts.is_root() {
                        self.apply_initial_slot(id);
                    } else {
                        self.apply_unset_slot(id);
                    }
                }
                CssWideKeyword::RevertLayer => {
                    if self.facts.is_root() {
                        if let Some(entry) = self.env.theme_vars.typed_entry(id)
                            && let Some((r_raw, r_val)) = entry.reduced_pair()
                        {
                            self.slots.insert(
                                id,
                                StaticSlot::Valid {
                                    val: r_val.clone(),
                                    raw: Some(r_raw.to_owned()),
                                    tainted: false,
                                },
                            );
                        } else {
                            self.apply_initial_slot(id);
                        }
                    } else {
                        self.apply_unset_slot(id);
                    }
                }
            }
            return;
        }
        let raw_str = raw_opt.unwrap_or_else(|| {
            if matches!(val, CssValue::Empty) {
                String::new()
            } else {
                serialize_css_value_raw(&val)
            }
        });
        if raw_str.len() > MAX_VAR_EXPANDED_BYTES {
            self.finish_failed_custom_slot(id);
            return;
        }
        if let Some(def) = self.prop_defs.get(&id)
            && def.syntax != PropertySyntax::Universal
        {
            #[cfg(not(feature = "runtime-css"))]
            {
                let needs_scheme = ast_contains_light_dark_fn(&val);
                let needs_fs = ast_contains_font_relative_unit(&val)
                    || (self.facts.is_root() && ast_contains_root_font_relative_unit(&val));
                let needs_lh = ast_contains_lh_unit(&val)
                    || (self.facts.is_root() && ast_contains_rlh_unit(&val));
                if needs_scheme || needs_fs || needs_lh {
                    self.typed_sources.insert(
                        id,
                        TypedSource {
                            ast: val.clone(),
                            raw: raw_str.clone(),
                            tainted,
                        },
                    );
                    if needs_scheme {
                        self.deferred_color_scheme.insert(id);
                    }
                    if needs_fs {
                        self.deferred_font_rel.insert(id);
                    }
                    if needs_lh {
                        self.deferred_lh_rel.insert(id);
                    }
                }
            }
            let Some(norm_raw) = validate_syntax_value_ast(
                &def.syntax,
                &val,
                &raw_str,
                calc_ctx,
                color_ctx,
                self.is_full_cascade(),
            ) else {
                self.finish_failed_custom_slot(id);
                return;
            };
            let norm_val = parse_static_css_value(&norm_raw).unwrap_or(val);
            self.slots.insert(
                id,
                StaticSlot::Valid {
                    val: norm_val,
                    raw: Some(norm_raw),
                    tainted,
                },
            );
            return;
        }
        self.slots.insert(
            id,
            StaticSlot::Valid {
                val,
                raw: Some(raw_str),
                tainted,
            },
        );
    }

    #[cfg(not(feature = "runtime-css"))]
    fn reevaluate_deferred_set(
        &mut self,
        ids: Vec<CustomPropId>,
        calc_ctx: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) {
        if ids.is_empty() {
            return;
        }
        let full_cascade = self.is_full_cascade();
        let mut changed = false;
        for id in ids {
            let Some(def) = self.prop_defs.get(&id) else {
                continue;
            };
            let Some(src) = self.typed_sources.get(&id).cloned() else {
                continue;
            };
            if let Some(norm_raw) = validate_syntax_value_ast(
                &def.syntax,
                &src.ast,
                &src.raw,
                calc_ctx,
                color_ctx,
                full_cascade,
            ) {
                let norm_val = parse_static_css_value(&norm_raw).unwrap_or(src.ast);
                self.slots.insert(
                    id,
                    StaticSlot::Valid {
                        val: norm_val,
                        raw: Some(norm_raw.clone()),
                        tainted: src.tainted,
                    },
                );
                self.resolved_raw
                    .insert(id, CustomPropValue::Valid(norm_raw));
                changed = true;
            } else {
                self.finish_failed_custom_slot(id);
                self.sync_resolved_raw_one(id);
                changed = true;
            }
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// 阶段 5a：按最终使用态 `color-scheme` 定稿含 `light-dark()`/系统色的已注册 `@property`。
    #[cfg(not(feature = "runtime-css"))]
    pub(crate) fn finalize_color_scheme_typed(
        &mut self,
        calc_ctx: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<(), ResolveError> {
        let ids: Vec<CustomPropId> = self.deferred_color_scheme.iter().copied().collect();
        self.reevaluate_deferred_set(ids, calc_ctx, color_ctx);
        Ok(())
    }

    /// 阶段 5b：按本元素最终 `font-size` 定稿含 `em`/`ex`/`ch`/`cap`/`ic`（及 `:root` `rem`）的已注册 `@property`。
    #[cfg(not(feature = "runtime-css"))]
    pub(crate) fn finalize_font_rel_typed(
        &mut self,
        calc_ctx: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<(), ResolveError> {
        let ids: Vec<CustomPropId> = self.deferred_font_rel.iter().copied().collect();
        self.reevaluate_deferred_set(ids, calc_ctx, color_ctx);
        Ok(())
    }

    /// 阶段 5c：按本元素最终 `line-height` 定稿含 `lh`（及 `:root` `rlh`）的已注册 `@property`。
    #[cfg(not(feature = "runtime-css"))]
    pub(crate) fn finalize_lh_typed(
        &mut self,
        calc_ctx: &CalcContext,
        color_ctx: &ColorEvalCtx,
    ) -> Result<(), ResolveError> {
        let ids: Vec<CustomPropId> = self.deferred_lh_rel.iter().copied().collect();
        self.reevaluate_deferred_set(ids, calc_ctx, color_ctx);
        Ok(())
    }

    fn sync_resolved_raw_one(&mut self, id: CustomPropId) {
        match self.slots.get(&id) {
            Some(StaticSlot::Valid { val, raw, .. }) => {
                let txt = raw.clone().unwrap_or_else(|| {
                    if matches!(val, CssValue::Empty) {
                        String::new()
                    } else {
                        serialize_css_value_raw(val)
                    }
                });
                if txt.len() > MAX_VAR_EXPANDED_BYTES {
                    self.resolved_raw
                        .insert(id, CustomPropValue::GuaranteedInvalid);
                } else {
                    self.resolved_raw.insert(id, CustomPropValue::Valid(txt));
                }
            }
            _ => {
                self.resolved_raw
                    .insert(id, CustomPropValue::GuaranteedInvalid);
            }
        }
    }

    fn rebuild_resolved_raw(&mut self) {
        self.resolved_raw.clear();
        let ids: Vec<CustomPropId> = self.slots.keys().copied().collect();
        for id in ids {
            self.sync_resolved_raw_one(id);
        }
    }

    fn apply_initial_slot(&mut self, id: CustomPropId) {
        if let Some(ast) = self.prop_initial_asts.get(&id) {
            let raw = self
                .prop_defs
                .get(&id)
                .and_then(|d| d.initial_value.clone());
            self.slots.insert(
                id,
                StaticSlot::Valid {
                    val: (**ast).clone(),
                    raw,
                    tainted: false,
                },
            );
        } else if let Some(def) = self.prop_defs.get(&id)
            && let Some(raw) = def.initial_value.as_deref()
            && let Some(ast) = parse_static_css_value(raw)
        {
            self.slots.insert(
                id,
                StaticSlot::Valid {
                    val: ast,
                    raw: Some(raw.to_owned()),
                    tainted: false,
                },
            );
        } else {
            self.slots.insert(id, StaticSlot::GuaranteedInvalid);
        }
    }

    /// 显式 `inherit` 关键字：可读取父元素的非继承 `@property`（`parent_style.slots`）。
    fn apply_inherited_slot(&mut self, id: CustomPropId) {
        if let Some((ast, raw, tainted)) = self.lookup_explicit_inherit_ast(id) {
            self.slots.insert(
                id,
                StaticSlot::Valid {
                    val: ast,
                    raw,
                    tainted,
                },
            );
        } else {
            self.slots.insert(id, StaticSlot::GuaranteedInvalid);
        }
    }

    /// `unset` / 非根 `revert` / 可继承 `@property` IACVT 回退：
    /// 绝不在 `:root` 恢复 `ThemeVars`，且绝不泄漏父级 `inherits: false` 的 `parent_style.slots`。
    fn apply_unset_slot(&mut self, id: CustomPropId) {
        let inherits = self.prop_defs.get(&id).is_none_or(|d| d.inherits);
        if inherits && !self.facts.is_root() {
            if let Some((ast, raw)) = self.lookup_inherited_ast_and_raw(id) {
                let tainted = self
                    .inherited
                    .attr_tainted_custom()
                    .is_some_and(|s| s.contains(&id));
                self.slots.insert(
                    id,
                    StaticSlot::Valid {
                        val: ast,
                        raw,
                        tainted,
                    },
                );
                return;
            }
            if !self.inherited.from_parent && self.seed_theme_var_into_slot(id) {
                return;
            }
        }
        self.apply_initial_slot(id);
    }

    fn finish_failed_custom_slot(&mut self, id: CustomPropId) {
        if let Some(def) = self.prop_defs.get(&id)
            && def.syntax != PropertySyntax::Universal
        {
            self.apply_unset_slot(id);
            return;
        }
        self.slots.insert(id, StaticSlot::GuaranteedInvalid);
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

    /// 仅读取合法继承自父级的自定义属性（严格排除 `parent_style.slots` 中的 `inherits: false` 槽位）。
    pub(super) fn lookup_inherited_ast_and_raw(
        &self,
        id: CustomPropId,
    ) -> Option<(CssValue, Option<String>)> {
        if self.facts.is_root() || !self.inherited.from_parent {
            return None;
        }
        let raw_opt = self
            .inherited
            .custom_props
            .as_ref()
            .and_then(|c| c.values.get(&id))
            .and_then(|v| v.as_valid().map(str::to_owned));
        if let Some(ast) = self.inherited.static_custom_ast().and_then(|m| m.get(&id)) {
            return Some((ast.clone(), raw_opt));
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
        None
    }

    fn lookup_explicit_inherit_ast(
        &self,
        id: CustomPropId,
    ) -> Option<(CssValue, Option<String>, bool)> {
        if let Some((ast, raw)) = self.lookup_inherited_ast_and_raw(id) {
            let tainted = self
                .inherited
                .attr_tainted_custom()
                .is_some_and(|s| s.contains(&id));
            return Some((ast, raw, tainted));
        }
        if !self.facts.is_root()
            && let Some(parent) = self.parent_style
            && let Some(val) = parent.slots.as_deref().and_then(|s| s.values.get(&id))
            && let Some(s) = val.as_valid()
            && let Some(ast) = parse_static_css_value(s)
        {
            let tainted = self
                .inherited
                .attr_tainted_custom()
                .is_some_and(|set| set.contains(&id));
            return Some((ast, Some(s.to_owned()), tainted));
        }
        if !self.facts.is_root()
            && !self.inherited.from_parent
            && let Some(entry) = self.env.theme_vars.typed_entry(id)
            && let Some((r_raw, r_val)) = entry.reduced_pair()
        {
            return Some((r_val.clone(), Some(r_raw.to_owned()), false));
        }
        None
    }

    fn is_valid_non_pending_var(&self, id: CustomPropId) -> bool {
        match self.slots.get(&id) {
            Some(StaticSlot::Valid { .. }) => true,
            Some(_) => false,
            None => {
                if self.lookup_inherited_ast_and_raw(id).is_some() {
                    return true;
                }
                if self.is_virtual_root() && self.env.theme_vars.get(id).is_some() {
                    return true;
                }
                matches!(
                    self.delta_base.and_then(|b| b.values.get(&id)),
                    Some(CustomPropValue::Valid(_))
                )
            }
        }
    }

    fn lookup_var_for_custom_step(&self, name: &str, from_theme: bool) -> StaticVarLookup {
        let Some(id) = CustomPropId::lookup_existing(name) else {
            return StaticVarLookup::Missing(name.to_owned());
        };
        if let Some(m) = self.missing_theme_causes.get(&id)
            && self.env.is_strict_missing_var(m)
        {
            return StaticVarLookup::Missing(m.clone());
        }
        if !from_theme || self.facts.is_root() {
            match self.slots.get(&id) {
                Some(StaticSlot::Valid { val, raw, tainted }) => {
                    return StaticVarLookup::Valid {
                        val: val.clone(),
                        raw: raw.clone(),
                        tainted: *tainted,
                    };
                }
                Some(_) => return StaticVarLookup::GuaranteedInvalid,
                None => {}
            }
        } else if let Some(StaticSlot::Valid { val, raw, tainted }) = self.slots.get(&id)
            && self.env.theme_vars.get(id).is_some()
        {
            return StaticVarLookup::Valid {
                val: val.clone(),
                raw: raw.clone(),
                tainted: *tainted,
            };
        }
        if self.delta_from_inherited
            && let Some(m) = self
                .inherited
                .missing_theme_causes()
                .and_then(|map| map.get(&id))
            && self.env.is_strict_missing_var(m)
        {
            return StaticVarLookup::Missing(m.clone());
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
        if self.is_virtual_root() {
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
        }
        StaticVarLookup::Missing(name.to_owned())
    }
}
