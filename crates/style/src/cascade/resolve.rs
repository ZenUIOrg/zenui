//! CSS 级联决胜与计算样式求值引擎（`Resolve` 阶段核心）。
//!
//! 严格按 CSS 依赖拓扑顺序执行：
//! 1. 跨样式表构建全原点层次化 `OriginLayerTable`，匹配活动 `@property` 与命中规则声明；
//! 2. 自定义属性（`--*`）迭代活跃图归约 + Tarjan SCC 循环检测与记号级 `var()`/`attr()` 代换；
//! 3. `direction` 优先求值（不受 `all` 简写影响，可使用 `var()` 与 `inherit`）；
//! 4. 按 `direction` 统一展开简写并映射逻辑属性到物理长手，处理 `revert` / `revert-layer`；
//! 5. `color-scheme` 与 `font-size` 求值（仅绝对单位乘 `text_scale`，杜绝 `rem`/`em` 双重缩放），
//!    并完成依赖 `em` / `light-dark()` 的已注册 `@property` 最终求值；
//! 6. `color` 求值（自身 `currentColor` 取父级计算色）与其余全部物理长手求值；
//! 7. used-value 修正（`border-style: none|hidden` 边框宽度归零与 `forced-colors` 强制配色）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css::value::{CssColor, CssValue, CssWideKeyword};

use super::calc_eval::{CalcContext, computed_line_height_px};
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, ContainerTypeVal, Inherited};
use super::decl_validate::is_valid_physical_longhand;
use super::facts::{ContainerTypeFact, Environment, Facts, ResolveError};
use super::matcher::{conditions_active, match_selector_list};
use super::matcher_conditions::{document_conditions_active, resolve_container_unit_basis_opt};
use super::property::{CustomPropId, PropertyId, StandardProperty};
use super::resolve_apply::apply_standard_longhand;
use super::resolve_apply_eval::eval_font_size;
use super::resolve_attr::has_attr_tainted_url;
use super::resolve_custom::{
    CustomResolver, reparse_substituted_value, resolve_direction, substitute_resolved_vars_checked,
    substitute_resolved_vars_for_font_size,
};
use super::resolve_format::{format_computed_property_default, format_computed_property_typed};
use super::resolve_inherit::reapply_current_color_expr;
use super::resolve_reset::{
    apply_animation_duration_resolution, apply_border_style_width_zeroing, apply_forced_colors,
    apply_overflow_normalization, compute_used_color_scheme, copy_property_from_parent,
    effective_system_colors, evaluated_color_from_parts, is_default_root_color_context,
    parent_evaluated_color, reset_property_to_initial,
};
use super::sheet::{
    CascadeKey, CascadeSpecificity, CompiledSheet, OriginLayerTable, RegisteredProperty,
    StyleLayers,
};
use super::shorthand::{
    ExpandedDecl, canonical_physical_prop, expand_shorthand_after_var, expand_to_physical,
    serialize_css_value_raw,
};
use super::types::{CascadeDirection, FixedPx, ForcedColorAdjust, ForcedColorsPref, MathF64};
use super::value::{Decl, css_value_contains_attr, css_value_contains_var};
use super::{Importance, Origin};

/// `var()` 嵌套展开最大深度（防止指数级展开 DoS）。
pub(crate) const MAX_VAR_DEPTH: usize = 64;

/// 单次 `var()` 展开结果的最大字节上限（防止自定义属性指数级膨胀）。
pub(crate) const MAX_VAR_EXPANDED_BYTES: usize = 65_536;

/// 单次 `var()` / `attr()` 替换或依赖遍历允许的最大展开步数（防止零输出指数级二元 DAG DoS）。
pub(crate) const MAX_SUBST_STEPS: usize = 4_096;

/// 单元素自定义属性槽位累计最大字节数（1 MiB，防止大批量 64 KB 自定义属性放大单元素内存）。
pub(crate) const MAX_ELEMENT_CUSTOM_PROP_BYTES: usize = 1_048_576;

/// 单个属性的级联决胜与计算值追踪记录（供诊断、冲突解释与语料核对使用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyTrace {
    /// 规范计算值字符串。
    pub value: String,
    /// 级联胜出规则的来源标签（如 Tailwind 类名或 `None`）。
    pub winner: Option<String>,
    /// 所有命中且写入该属性的规则标签集合（按字典序去重）。
    pub matched: Vec<String>,
    /// 胜出声明是否在计算值阶段触发了 IACVT 回退。
    pub invalid_at_computed_value_time: bool,
}

/// 一次完整 resolve 的追踪输出（[`ComputedStyle`] + 命中规则特异性 + 逐属性决胜记录）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveTrace {
    /// 最终定点、`Eq` 计算样式。
    pub style: ComputedStyle,
    /// 每个已命中规则标签对应的最高实际命中特异性（用于核对语料 `specificity` 字段）。
    pub matched_specificity: BTreeMap<String, CascadeSpecificity>,
    /// 逐标准属性与自定义属性的追踪记录（键为规范 CSS 属性名）。
    pub properties: BTreeMap<String, PropertyTrace>,
}

impl ResolveTrace {
    /// 读取指定 CSS 长手属性（物理长手、方向逻辑属性或 `--*` 自定义属性）的规范计算值字符串。
    ///
    /// 若该属性本次未由任何规则写入，标准物理/逻辑长手返回其从 [`ComputedStyle`] 派生的
    /// 初始或继承计算值；简写属性与未命中的自定义属性返回空串 `""`。
    pub fn computed_value(&self, property: &str) -> String {
        if let Some(entry) = self.properties.get(property) {
            return entry.value.clone();
        }
        match PropertyId::lookup_existing(property) {
            Some(PropertyId::Standard(std_prop)) => {
                if matches!(
                    std_prop,
                    StandardProperty::WebkitHyphens
                        | StandardProperty::WebkitBackdropFilter
                        | StandardProperty::MozOsxFontSmoothing
                ) {
                    return String::new();
                }
                let target = canonical_physical_prop(std_prop, self.style.props.direction);
                if target != std_prop
                    && let Some(entry) = self.properties.get(target.css_name())
                {
                    return entry.value.clone();
                }
                format_computed_property_default(target, &self.style, None)
            }
            Some(PropertyId::Custom(cid)) => {
                if let Some(ref slots) = self.style.slots
                    && let Some(val) = slots.values.get(&cid)
                {
                    return zenui_css::lexer::trim_css_ascii_ws(val.as_valid().unwrap_or(""))
                        .to_owned();
                }
                if let Some(ref custom) = self.style.custom
                    && let Some(val) = custom.values.get(&cid)
                {
                    return zenui_css::lexer::trim_css_ascii_ws(val.as_valid().unwrap_or(""))
                        .to_owned();
                }
                String::new()
            }
            None => String::new(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct RawCandidate {
    pub(crate) key: CascadeKey,
    pub(crate) logical_layer: u32,
    pub(crate) decl: Decl,
    pub(crate) label: Option<String>,
}

#[derive(Clone)]
struct PhysicalCandidate {
    key: CascadeKey,
    logical_layer: u32,
    expanded: ExpandedDecl,
    label: Option<String>,
}

/// 不带追踪信息的生产求值入口。
pub(crate) fn resolve_layers_inner(
    layers: &StyleLayers<'_>,
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
) -> Result<ComputedStyle, ResolveError> {
    let trace =
        resolve_layers_with_trace_inner(layers, facts, inherited, parent_style, env, false)?;
    Ok(trace.style)
}

/// 带完整追踪信息的求值入口（供诊断工具与语料核对测试使用）。
pub(crate) fn resolve_layers_with_trace_inner(
    layers: &StyleLayers<'_>,
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
    record_trace: bool,
) -> Result<ResolveTrace, ResolveError> {
    // 阶段 1a：跨全部原点预收集活动 `@property` 注册，确保 `@container style(--typed: ...)` 在规则匹配期
    // 无论 `@property` 声明位于前后样式表都能按最终注册语法求值。
    let layer_table = OriginLayerTable::build(layers, env);
    let mut prop_defs_ranked: BTreeMap<CustomPropId, ((u32, usize, usize), RegisteredProperty)> =
        BTreeMap::new();
    for (origin, sheets) in [
        (Origin::Base, layers.base),
        (Origin::Components, layers.components),
        (Origin::Utilities, layers.utilities),
    ] {
        collect_origin_properties(origin, sheets, &layer_table, env, &mut prop_defs_ranked);
    }
    let prop_defs: BTreeMap<CustomPropId, RegisteredProperty> = prop_defs_ranked
        .into_iter()
        .map(|(k, (_, v))| (k, v))
        .collect();

    // 阶段 1b：跨样式表收集全部命中规则声明。
    let mut raw_custom: BTreeMap<CustomPropId, Vec<RawCandidate>> = BTreeMap::new();
    let mut raw_standard: Vec<RawCandidate> = Vec::new();
    let mut matched_specificity: BTreeMap<String, CascadeSpecificity> = BTreeMap::new();

    for (origin, sheets) in [
        (Origin::Base, layers.base),
        (Origin::Components, layers.components),
        (Origin::Utilities, layers.utilities),
    ] {
        collect_origin_sheets(
            origin,
            sheets,
            &layer_table,
            facts,
            inherited,
            &prop_defs,
            env,
            &mut raw_custom,
            &mut raw_standard,
            &mut matched_specificity,
            record_trace,
        );
    }

    // Inline 声明（统一级联 `Decl` 与旧类型化 `InlineDecl::new` 均在同一规则模型中参与决胜）
    let inline_ll = layer_table.inline_logical_layer();
    let lowered_inline = super::legacy_inline::lower_inline_batch(layers.inline)?;
    for (order, decl) in lowered_inline {
        if let PropertyId::Standard(std_prop) = decl.property
            && !matches!(decl.value, super::value::Value::Wide(_))
        {
            let css_val = decl.value.to_css_value();
            let raw_opt = decl.value.raw_var_text();
            if !super::decl_validate::is_valid_full_cascade_decl(
                std_prop,
                &css_val,
                raw_opt.as_deref(),
            ) {
                continue;
            }
        }
        let importance = if decl.important {
            Importance::Important
        } else {
            Importance::Normal
        };
        let key = CascadeKey::new(
            Origin::Inline,
            importance,
            0,
            CascadeSpecificity::ZERO,
            0,
            0,
            order,
        );
        let cand = RawCandidate {
            key,
            logical_layer: inline_ll,
            decl,
            label: None,
        };
        match decl.property {
            PropertyId::Custom(id) => raw_custom.entry(id).or_default().push(cand),
            PropertyId::Standard(_) => raw_standard.push(cand),
        }
    }

    // 阶段 2：求值自定义属性（确定性活跃依赖图 + Tarjan SCC 循环检测 + 记号级 `var()`/`attr()` 代换）。
    let mut custom_state =
        CustomResolver::new(&prop_defs, &raw_custom, facts, inherited, parent_style, env);
    custom_state.resolve_all()?;

    // 阶段 3：求值 `direction`（独立于 `all` 简写，可使用 `var()` 与 `inherit`）。
    let direction_cands: Vec<RawCandidate> = raw_standard
        .iter()
        .filter(|c| c.decl.property == PropertyId::Standard(StandardProperty::Direction))
        .cloned()
        .collect();
    let (resolved_dir, dir_trace) = resolve_direction(
        &direction_cands,
        &custom_state,
        facts,
        inherited,
        inherited.from_parent || parent_style.is_some(),
        env,
        record_trace,
    )?;

    // 阶段 4：按已解析的 `direction` 统一展开简写并映射逻辑属性到物理长手。
    let mut physical_slots: BTreeMap<StandardProperty, Vec<PhysicalCandidate>> = BTreeMap::new();
    for cand in &raw_standard {
        let PropertyId::Standard(std_prop) = cand.decl.property else {
            continue;
        };
        if std_prop == StandardProperty::Direction {
            continue;
        }
        let css_val = cand.decl.value.to_css_value();
        let raw_var = cand.decl.value.raw_var_text();
        let expanded_list =
            expand_to_physical(std_prop, &css_val, raw_var.as_deref(), resolved_dir);
        for expanded in expanded_list {
            let target = match &expanded {
                ExpandedDecl::Direct { target, .. } => *target,
                ExpandedDecl::PendingShorthand { target, .. } => *target,
            };
            physical_slots
                .entry(target)
                .or_default()
                .push(PhysicalCandidate {
                    key: cand.key,
                    logical_layer: cand.logical_layer,
                    expanded,
                    label: cand.label.clone(),
                });
        }
    }

    // 初始化 `ComputedStyle`：CSS 初始值 + 继承属性来自 `inherited`。
    let mut style = initial_style_from_inherited(inherited, resolved_dir);

    let mut prop_traces: BTreeMap<String, PropertyTrace> = BTreeMap::new();
    if let Some(tr) = dir_trace {
        prop_traces.insert("direction".to_owned(), tr);
    }
    let mut exact_colors: BTreeMap<StandardProperty, EvaluatedColor> = BTreeMap::new();
    let mut current_color_props: BTreeSet<StandardProperty> = BTreeSet::new();

    // 阶段 5a：求值 `color-scheme`，确定本元素 `light-dark()` 生效配色方案。
    let initial_root_fs_px = inherited
        .root_font_size_px
        .map_or_else(|| env.scaled_root_font_size().to_f64_px(), MathF64::to_f64);
    let initial_root_lh_px = inherited
        .root_line_height_px
        .map_or(initial_root_fs_px * 1.2, MathF64::to_f64);
    let parent_lh_px = computed_line_height_px(
        inherited.line_height,
        inherited.line_height_exact,
        inherited.font_size.to_f64_px(),
    );
    let (outer_cq_w, outer_cq_h) = resolve_container_unit_basis_opt(facts, inherited);
    let cq_w_px = outer_cq_w.map_or(env.viewport_width.to_f64_px(), FixedPx::to_f64_px);
    let cq_h_px = outer_cq_h.map_or(env.viewport_height.to_f64_px(), FixedPx::to_f64_px);
    let base_calc_ctx = CalcContext {
        root_font_size_px: initial_root_fs_px,
        elem_font_size_px: inherited.font_size.to_f64_px(),
        root_line_height_px: initial_root_lh_px,
        elem_line_height_px: parent_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let inherited_scheme =
        compute_used_color_scheme(inherited.color_scheme.as_deref(), env.color_scheme);
    let bootstrap_color_ctx = ColorEvalCtx {
        current_color: parent_evaluated_color(inherited, env, inherited_scheme),
        system_colors: effective_system_colors(env, inherited_scheme),
        used_color_scheme: inherited_scheme,
        calc: base_calc_ctx,
    };
    let mut cyclic_shorthand_keys: BTreeSet<CascadeKey> = BTreeSet::new();
    if let Some(cands) = physical_slots.get(&StandardProperty::ForcedColorAdjust) {
        eval_physical_slot(
            StandardProperty::ForcedColorAdjust,
            cands,
            &mut style,
            &custom_state,
            &base_calc_ctx,
            &bootstrap_color_ctx,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
    }
    if let Some(cands) = physical_slots.get(&StandardProperty::ColorScheme) {
        eval_physical_slot(
            StandardProperty::ColorScheme,
            cands,
            &mut style,
            &custom_state,
            &base_calc_ctx,
            &bootstrap_color_ctx,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
    }
    if env.forced_colors == ForcedColorsPref::Active
        && style.props.forced_color_adjust == ForcedColorAdjust::Auto
    {
        style.props.color_scheme = Some(Arc::from("light dark"));
        if record_trace && let Some(tr) = prop_traces.get_mut("color-scheme") {
            tr.value = "light dark".to_owned();
        }
    }
    let used_color_scheme =
        compute_used_color_scheme(style.props.color_scheme.as_deref(), env.color_scheme);
    let effective_palette = effective_system_colors(env, used_color_scheme);
    let parent_eval_color = parent_evaluated_color(inherited, env, used_color_scheme);
    let color_ctx_scheme = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: base_calc_ctx,
    };
    custom_state.finalize_color_scheme_typed(&base_calc_ctx, &color_ctx_scheme)?;

    // 阶段 5b：求值 `font-size`（仅绝对单位乘 `text_scale`，且 `%` 基数为父级 `font-size`、`lh` 基数为父级 `line-height`；
    // 若 `font-size` 与含字体/行高相对单位的已注册自定义属性构成循环，环上全部属性与 `font-size` 均回退）。
    let font_size_ctx = CalcContext {
        root_font_size_px: initial_root_fs_px,
        elem_font_size_px: inherited.font_size.to_f64_px(),
        root_line_height_px: initial_root_lh_px,
        elem_line_height_px: parent_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: true,
        percent_basis_px: Some(inherited.font_size.to_f64_px()),
    };
    let color_ctx_for_font = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: font_size_ctx,
    };
    if let Some(cands) = physical_slots.get(&StandardProperty::FontSize) {
        let mut font_size_cyclic = false;
        if let Some((raw_fs, wrappers_fs, fs_shorthand_key)) = winning_candidate_var_raw(
            cands,
            StandardProperty::FontSize,
            &custom_state,
            facts,
            resolved_dir,
            env,
        )? {
            if custom_state.detect_and_break_deferred_cycle(
                &raw_fs,
                &wrappers_fs,
                true,
                &base_calc_ctx,
                &color_ctx_scheme,
            )? {
                font_size_cyclic = true;
                if let Some(key) = fs_shorthand_key {
                    cyclic_shorthand_keys.insert(key);
                }
            }
            // CSS Variables 1 简写原子性：若同一 `font` 简写同时赢得 `font-size` 与 `line-height`，
            // 在应用 `font-size` 前预检 `line-height` 分量的 `lh` 环（不短接，确保双环两端均断环），
            // 防止半生效（`font-size` 生效而 `line-height`/`font-family` IACVT）。
            if let Some(key) = fs_shorthand_key
                && let Some(lh_cands) = physical_slots.get(&StandardProperty::LineHeight)
                && let Some((raw_lh, wrappers_lh, lh_key)) = winning_candidate_var_raw(
                    lh_cands,
                    StandardProperty::LineHeight,
                    &custom_state,
                    facts,
                    resolved_dir,
                    env,
                )?
                && lh_key == Some(key)
                && custom_state.detect_and_break_deferred_cycle(
                    &raw_lh,
                    &wrappers_lh,
                    false,
                    &base_calc_ctx,
                    &color_ctx_scheme,
                )?
            {
                font_size_cyclic = true;
                cyclic_shorthand_keys.insert(key);
            }
        }
        if font_size_cyclic {
            style.text.font_size = inherited.font_size;
            if record_trace {
                let mut matched: Vec<String> =
                    cands.iter().filter_map(|c| c.label.clone()).collect();
                matched.sort();
                matched.dedup();
                prop_traces.insert(
                    "font-size".to_owned(),
                    PropertyTrace {
                        value: format_computed_property_default(
                            StandardProperty::FontSize,
                            &style,
                            None,
                        ),
                        winner: None,
                        matched,
                        invalid_at_computed_value_time: true,
                    },
                );
            }
        } else {
            eval_physical_slot(
                StandardProperty::FontSize,
                cands,
                &mut style,
                &custom_state,
                &font_size_ctx,
                &color_ctx_for_font,
                facts,
                inherited,
                parent_style,
                env,
                resolved_dir,
                &cyclic_shorthand_keys,
                &mut exact_colors,
                &mut current_color_props,
                &mut prop_traces,
                record_trace,
            )?;
        }
    }

    // 用当前元素最终 `font-size` 定稿仅依赖字号的 `@property`（`em`/`ex`/`ch`/`cap`/`ic`
    // 及 `:root` 下 `rem`/`rex`/`rch`/`rcap`/`ric`），供随后的 `line-height` 消费。
    if facts.is_root() {
        style.root_font_size_px = Some(MathF64::from_f64(style.text.font_size.to_f64_px()));
    }
    let final_root_fs_px = style
        .root_font_size_px
        .map_or(initial_root_fs_px, MathF64::to_f64);
    let post_fs_calc_ctx = CalcContext {
        root_font_size_px: final_root_fs_px,
        elem_font_size_px: style.text.font_size.to_f64_px(),
        root_line_height_px: initial_root_lh_px,
        elem_line_height_px: parent_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let color_ctx_post_fs = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: post_fs_calc_ctx,
    };
    custom_state.finalize_font_rel_typed(&post_fs_calc_ctx, &color_ctx_post_fs)?;

    // 阶段 5b½：求值 `line-height`（`em`/`%` 基于自身 `font-size`，`lh` 基于父级 `line-height`；
    // 检测并打断 `line-height` 与含 `lh` 的已注册属性循环）。
    let line_height_ctx = post_fs_calc_ctx.with_percent_basis(style.text.font_size.to_f64_px());
    let color_ctx_for_lh = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: line_height_ctx,
    };
    if let Some(cands) = physical_slots.get(&StandardProperty::LineHeight) {
        let mut line_height_cyclic = false;
        if let Some((raw_lh, wrappers, lh_key)) = winning_candidate_var_raw(
            cands,
            StandardProperty::LineHeight,
            &custom_state,
            facts,
            resolved_dir,
            env,
        )? {
            if lh_key.is_some_and(|k| cyclic_shorthand_keys.contains(&k)) {
                line_height_cyclic = true;
            } else if custom_state.detect_and_break_deferred_cycle(
                &raw_lh,
                &wrappers,
                false,
                &post_fs_calc_ctx,
                &color_ctx_post_fs,
            )? {
                line_height_cyclic = true;
                if let Some(key) = lh_key {
                    cyclic_shorthand_keys.insert(key);
                }
            }
        }
        if line_height_cyclic {
            style.text.line_height = inherited.line_height;
            style.line_height_exact = inherited.line_height_exact;
            if record_trace {
                let mut matched: Vec<String> =
                    cands.iter().filter_map(|c| c.label.clone()).collect();
                matched.sort();
                matched.dedup();
                prop_traces.insert(
                    "line-height".to_owned(),
                    PropertyTrace {
                        value: format_computed_property_default(
                            StandardProperty::LineHeight,
                            &style,
                            None,
                        ),
                        winner: None,
                        matched,
                        invalid_at_computed_value_time: true,
                    },
                );
            }
        } else {
            eval_physical_slot(
                StandardProperty::LineHeight,
                cands,
                &mut style,
                &custom_state,
                &line_height_ctx,
                &color_ctx_for_lh,
                facts,
                inherited,
                parent_style,
                env,
                resolved_dir,
                &cyclic_shorthand_keys,
                &mut exact_colors,
                &mut current_color_props,
                &mut prop_traces,
                record_trace,
            )?;
        }
    }
    let elem_lh_px = computed_line_height_px(
        style.text.line_height,
        style.line_height_exact,
        style.text.font_size.to_f64_px(),
    );
    if facts.is_root() {
        style.root_line_height_px = Some(MathF64::from_f64(elem_lh_px));
    }
    let final_root_lh_px = style
        .root_line_height_px
        .map_or(initial_root_lh_px, MathF64::to_f64);

    // 阶段 5c：用当前元素最终 `font-size` 与 `line-height` 完成含 `lh` 的延迟已注册 `@property` 绝对化。
    let elem_calc_ctx = CalcContext {
        root_font_size_px: final_root_fs_px,
        elem_font_size_px: style.text.font_size.to_f64_px(),
        root_line_height_px: final_root_lh_px,
        elem_line_height_px: elem_lh_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_w_px),
        container_height_px: Some(cq_h_px),
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let color_ctx_self_color = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: elem_calc_ctx,
    };
    custom_state.finalize_lh_typed(&elem_calc_ctx, &color_ctx_self_color)?;

    // 阶段 6a：求值 `color`（`forced-color-adjust` 已在阶段 5a 定稿；`none` 继承父级未强制色，
    // `preserve-parent-color` 继承父级已强制色；自身 `currentColor` 及 `color-mix(..., currentColor, ...)` 取父级计算色）。
    let effective_parent_color = if env.forced_colors == ForcedColorsPref::Active
        && style.props.forced_color_adjust == ForcedColorAdjust::None
        && let Some((uc, ref ucss, usys, uexact)) = inherited.unforced_color
    {
        style.text.color = uc;
        style.color_css = ucss.clone();
        style.color_system = usys;
        style.color_exact = uexact;
        evaluated_color_from_parts(
            uc,
            ucss.as_deref(),
            usys,
            uexact,
            inherited,
            env,
            used_color_scheme,
        )
    } else if is_default_root_color_context(facts, inherited, parent_style) {
        style.text.color = effective_palette.canvas_text;
        EvaluatedColor::from_rgba8(effective_palette.canvas_text)
    } else {
        parent_eval_color
    };
    let color_ctx_for_color = ColorEvalCtx {
        current_color: effective_parent_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: elem_calc_ctx,
    };
    if let Some(cands) = physical_slots.get(&StandardProperty::Color) {
        eval_physical_slot(
            StandardProperty::Color,
            cands,
            &mut style,
            &custom_state,
            &elem_calc_ctx,
            &color_ctx_for_color,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
    }
    let color_inherited_from_parent = !exact_colors.contains_key(&StandardProperty::Color)
        || current_color_props.contains(&StandardProperty::Color);
    let resolved_color = exact_colors
        .get(&StandardProperty::Color)
        .copied()
        .unwrap_or(effective_parent_color);
    if resolved_color.needs_exact_css_text() {
        style.color_css = Some(Arc::from(resolved_color.to_css_string().as_str()));
    } else {
        style.color_css = None;
    }
    style.color_system = resolved_color.system_kind();
    style.color_exact = Some(resolved_color.to_exact());

    // CSS 初始值：`border-color`、`text-decoration-color` 与 `outline-color` 默认取 `currentColor`。
    let cur_rgba = resolved_color.to_rgba8();
    style.paint.border_color = super::types::BoxEdges::all(cur_rgba);
    style.text.text_decoration_color = cur_rgba;
    style.paint.outline_color = cur_rgba;
    if let Some(ccss) = style.color_css.clone() {
        for p in [
            StandardProperty::BorderTopColor,
            StandardProperty::BorderRightColor,
            StandardProperty::BorderBottomColor,
            StandardProperty::BorderLeftColor,
            StandardProperty::OutlineColor,
            StandardProperty::TextDecorationColor,
        ] {
            style.set_text_override(p, Arc::clone(&ccss));
        }
    }
    if let Some(sys) = style.color_system {
        for p in [
            StandardProperty::BorderTopColor,
            StandardProperty::BorderRightColor,
            StandardProperty::BorderBottomColor,
            StandardProperty::BorderLeftColor,
            StandardProperty::OutlineColor,
            StandardProperty::TextDecorationColor,
        ] {
            style.set_system_color_prop(p, sys);
        }
    }

    let color_ctx = ColorEvalCtx {
        current_color: resolved_color,
        system_colors: effective_palette,
        used_color_scheme,
        calc: elem_calc_ctx,
    };

    // 阶段 6a½：对从父级自动继承的符号 `currentColor` 属性按本元素最终 `color` 重新求值，
    // 确保 `text-shadow`/`caret-color`/`accent-color`/`fill`/`stroke`/`scrollbar-color`/`list-style-image`
    // 等继承属性在后代覆盖 `color` 后解析至后代自身前景色并继续向更深后代传播。
    if let Some(ref cc_map) = inherited.inherited_current_color_exprs {
        for (&prop, expr) in cc_map.as_ref() {
            reapply_current_color_expr(
                prop,
                expr,
                &mut style,
                &elem_calc_ctx,
                &color_ctx,
                facts,
                inherited,
                env,
                &mut exact_colors,
                &mut current_color_props,
            );
        }
    }

    // 阶段 6b：按确定性属性枚举顺序求值其余所有物理长手。
    for (&prop, cands) in &physical_slots {
        if matches!(
            prop,
            StandardProperty::ColorScheme
                | StandardProperty::FontSize
                | StandardProperty::LineHeight
                | StandardProperty::ForcedColorAdjust
                | StandardProperty::Color
        ) {
            continue;
        }
        eval_physical_slot(
            prop,
            cands,
            &mut style,
            &custom_state,
            &elem_calc_ctx,
            &color_ctx,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &cyclic_shorthand_keys,
            &mut exact_colors,
            &mut current_color_props,
            &mut prop_traces,
            record_trace,
        )?;
    }

    // 阶段 7：Used-value / 跨属性计算值修正（`border-style: none|hidden` 归零边框宽度、`overflow` 配对规范化、`animation-duration: auto` 时间线收敛 + `forced-colors` 强制系统色）。
    apply_border_style_width_zeroing(&mut style, &mut prop_traces, record_trace);
    apply_overflow_normalization(&mut style, &mut prop_traces, record_trace);
    apply_animation_duration_resolution(&mut style, &mut prop_traces, record_trace);
    apply_forced_colors(
        &mut style,
        inherited,
        color_inherited_from_parent,
        env,
        &mut exact_colors,
        &current_color_props,
        &mut prop_traces,
        record_trace,
    );

    // 写入自定义属性槽位与追踪表
    custom_state.commit_into_style(&mut style, &mut prop_traces, record_trace);
    if facts.pseudo_element.is_none()
        && let Some(subject) = facts.subject()
    {
        style.facts_container_type = match subject.container_type {
            ContainerTypeFact::Normal => ContainerTypeVal::Normal,
            ContainerTypeFact::InlineSize => ContainerTypeVal::InlineSize,
            ContainerTypeFact::Size => ContainerTypeVal::Size,
        };
        if !subject.container_names.is_empty() {
            style.facts_container_names = Some(Arc::from(subject.container_names.join(" ")));
        }
        style.outer_cq_w = outer_cq_w;
        style.outer_cq_h = outer_cq_h;
        style.facts_container_size = subject.container_size;
        if !subject.attrs.is_empty() {
            style.container_attrs = Some(Arc::new(subject.attrs.clone()));
        }
    }

    Ok(ResolveTrace {
        style,
        matched_specificity,
        properties: prop_traces,
    })
}

fn collect_origin_properties(
    origin: Origin,
    sheets: &[&CompiledSheet],
    layer_table: &OriginLayerTable,
    env: &Environment,
    prop_defs: &mut BTreeMap<CustomPropId, ((u32, usize, usize), RegisteredProperty)>,
) {
    for (sheet_idx, sheet) in sheets.iter().enumerate() {
        for (prop_idx, prop_rule) in sheet.data.properties.iter().enumerate() {
            if document_conditions_active(&prop_rule.conditions, env) {
                let (_, logical_layer) = layer_table.resolve_rank(
                    origin,
                    sheet_idx,
                    prop_rule.layer.as_deref(),
                    Importance::Normal,
                );
                let rank = (logical_layer, sheet_idx, prop_idx);
                let replace = prop_defs
                    .get(&prop_rule.prop.name)
                    .is_none_or(|(prev, _)| rank >= *prev);
                if replace {
                    prop_defs.insert(prop_rule.prop.name, (rank, prop_rule.prop.clone()));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_origin_sheets(
    origin: Origin,
    sheets: &[&CompiledSheet],
    layer_table: &OriginLayerTable,
    facts: &Facts,
    inherited: &Inherited,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    env: &Environment,
    raw_custom: &mut BTreeMap<CustomPropId, Vec<RawCandidate>>,
    raw_standard: &mut Vec<RawCandidate>,
    matched_specificity: &mut BTreeMap<String, CascadeSpecificity>,
    record_trace: bool,
) {
    for (sheet_idx, sheet) in sheets.iter().enumerate() {
        for rule in &sheet.data.rules {
            if !conditions_active(&rule.conditions, facts, inherited, prop_defs, env) {
                continue;
            }
            let Some(spec) = (if rule.match_subject_directly {
                facts
                    .pseudo_element
                    .is_none()
                    .then_some(CascadeSpecificity::new(0, 1, 0))
            } else {
                match_selector_list(&rule.selector, facts, env)
            }) else {
                continue;
            };
            if record_trace && let Some(ref lbl) = rule.label {
                matched_specificity
                    .entry(lbl.clone())
                    .and_modify(|prev| {
                        if spec > *prev {
                            *prev = spec;
                        }
                    })
                    .or_insert(spec);
            }
            for (decl_idx, &decl) in rule.decls.iter().enumerate() {
                let importance = if decl.important {
                    Importance::Important
                } else {
                    Importance::Normal
                };
                let (layer_rank, logical_layer) =
                    layer_table.resolve_rank(origin, sheet_idx, rule.layer.as_deref(), importance);
                let key = CascadeKey::new(
                    origin,
                    importance,
                    layer_rank,
                    spec,
                    sheet_idx as u32,
                    rule.rule_order,
                    decl_idx as u32,
                );
                let cand = RawCandidate {
                    key,
                    logical_layer,
                    decl,
                    label: rule.label.clone(),
                };
                match decl.property {
                    PropertyId::Custom(id) => raw_custom.entry(id).or_default().push(cand),
                    PropertyId::Standard(_) => raw_standard.push(cand),
                }
            }
        }
    }
}

type WinningVarRaw = (String, Vec<CustomPropId>, Option<CascadeKey>);

fn winning_candidate_var_raw(
    cands: &[PhysicalCandidate],
    target_prop: StandardProperty,
    custom: &CustomResolver<'_>,
    facts: &Facts,
    dir: CascadeDirection,
    env: &Environment,
) -> Result<Option<WinningVarRaw>, ResolveError> {
    let include_font_rel = target_prop == StandardProperty::FontSize;
    let mut active: Vec<usize> = (0..cands.len()).collect();
    active.sort_by_key(|&i| cands[i].key);
    let mut max_ll: Option<u32> = None;

    while let Some(idx) = active.pop() {
        let cand = &cands[idx];
        if max_ll.is_some_and(|lim| cand.logical_layer >= lim) {
            continue;
        }
        match &cand.expanded {
            ExpandedDecl::Direct {
                value: CssValue::Wide(CssWideKeyword::RevertLayer),
                ..
            } => {
                max_ll = Some(cand.logical_layer);
                continue;
            }
            ExpandedDecl::Direct {
                value: CssValue::Wide(CssWideKeyword::Revert),
                ..
            } => {
                return Ok(None);
            }
            ExpandedDecl::Direct {
                value,
                raw_var_text,
                ..
            } if css_value_contains_var(value) || css_value_contains_attr(value) => {
                let raw = raw_var_text
                    .clone()
                    .unwrap_or_else(|| serialize_css_value_raw(value));
                if custom.references_deferred_for(&raw, include_font_rel) {
                    return Ok(Some((raw, Vec::new(), None)));
                }
                // 若 `var()` / `attr()` 展开为 `revert` / `revert-layer`，继续检查下层候选是否含字号/行高循环。
                if let Some(sub) = substitute_resolved_vars_checked(&raw, custom, facts, false, 0)?
                {
                    match reparse_substituted_value(target_prop.css_name(), &sub.text) {
                        Some(CssValue::Wide(CssWideKeyword::RevertLayer)) => {
                            max_ll = Some(cand.logical_layer);
                            continue;
                        }
                        Some(CssValue::Wide(CssWideKeyword::Revert)) => {
                            return Ok(None);
                        }
                        _ => {}
                    }
                }
                return Ok(Some((raw, Vec::new(), None)));
            }
            ExpandedDecl::PendingShorthand {
                shorthand,
                raw_text,
                ..
            } => {
                let shorthand_key = (*shorthand == StandardProperty::Font).then_some(cand.key);
                let (slice, wrappers) = if *shorthand == StandardProperty::Font {
                    custom.font_shorthand_cycle_slice_and_wrappers(raw_text, target_prop)
                } else {
                    (raw_text.clone(), Vec::new())
                };
                if !slice.is_empty() && custom.references_deferred_for(&slice, include_font_rel) {
                    return Ok(Some((slice, wrappers, shorthand_key)));
                }
                if let Some(sub) =
                    substitute_resolved_vars_checked(raw_text, custom, facts, false, 0)?
                    && let Some(pairs) =
                        expand_shorthand_after_var(*shorthand, &sub.text, dir, env.capability)
                    && let Some((_, val)) = pairs.into_iter().find(|(p, _)| *p == target_prop)
                {
                    match val {
                        CssValue::Wide(CssWideKeyword::RevertLayer) => {
                            max_ll = Some(cand.logical_layer);
                            continue;
                        }
                        CssValue::Wide(CssWideKeyword::Revert) => {
                            return Ok(None);
                        }
                        _ => {}
                    }
                }
                return Ok((!slice.is_empty()).then_some((slice, wrappers, shorthand_key)));
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn eval_physical_slot(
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
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    current_color_props: &mut BTreeSet<StandardProperty>,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) -> Result<(), ResolveError> {
    let mut matched: Vec<String> = if record_trace {
        let mut m: Vec<String> = cands.iter().filter_map(|c| c.label.clone()).collect();
        m.sort();
        m.dedup();
        m
    } else {
        Vec::new()
    };

    let mut active: Vec<usize> = (0..cands.len()).collect();
    active.sort_by_key(|&i| cands[i].key);

    let mut chosen: Option<(usize, Option<CssValue>)> = None;
    let mut max_ll: Option<u32> = None;
    while let Some(idx) = active.pop() {
        let cand = &cands[idx];
        if max_ll.is_some_and(|lim| cand.logical_layer >= lim) {
            continue;
        }
        if let ExpandedDecl::Direct {
            value: CssValue::Wide(kw),
            ..
        } = &cand.expanded
        {
            match kw {
                CssWideKeyword::RevertLayer => {
                    max_ll = Some(cand.logical_layer);
                    continue;
                }
                CssWideKeyword::Revert => {
                    // 四档 Origin 均属 Author 原点：revert 回滚整组 Author 候选至继承/初始值。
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
                    let substituted = if prop == StandardProperty::FontSize {
                        substitute_resolved_vars_for_font_size(
                            &raw,
                            custom,
                            facts,
                            env.strict_theme_tokens,
                            0,
                        )?
                    } else {
                        substitute_resolved_vars_checked(
                            &raw,
                            custom,
                            facts,
                            env.strict_theme_tokens,
                            0,
                        )?
                    };
                    match substituted {
                        Some(sub)
                            if sub.tainted_spans.is_empty()
                                || !has_attr_tainted_url(&sub.text, &sub.tainted_spans) =>
                        {
                            reparse_substituted_value(prop.css_name(), &sub.text).filter(|v| {
                                (matches!(v, CssValue::Wide(_))
                                    || (!css_value_contains_var(v)
                                        && !css_value_contains_attr(v)
                                        && is_valid_physical_longhand(prop, v, Some(&sub.text))))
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
                    let substituted = if prop == StandardProperty::FontSize {
                        substitute_resolved_vars_for_font_size(
                            raw_text,
                            custom,
                            facts,
                            env.strict_theme_tokens,
                            0,
                        )?
                    } else {
                        substitute_resolved_vars_checked(
                            raw_text,
                            custom,
                            facts,
                            env.strict_theme_tokens,
                            0,
                        )?
                    };
                    match substituted {
                        Some(sub)
                            if sub.tainted_spans.is_empty()
                                || !has_attr_tainted_url(&sub.text, &sub.tainted_spans) =>
                        {
                            expand_shorthand_after_var(*shorthand, &sub.text, dir, env.capability)
                                .and_then(|pairs| {
                                    pairs.into_iter().find(|(p, _)| *p == prop).map(|(_, v)| v)
                                })
                        }
                        _ => None,
                    }
                }
            }
        };
        if let Some(CssValue::Wide(CssWideKeyword::RevertLayer)) = resolved {
            max_ll = Some(cand.logical_layer);
            continue;
        }
        if let Some(CssValue::Wide(CssWideKeyword::Revert)) = resolved {
            break;
        }
        chosen = Some((idx, resolved));
        break;
    }

    let Some((idx, resolved_css_val)) = chosen else {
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
        return Ok(());
    };

    let winner = &cands[idx];
    let winner_label = winner.label.clone();
    let mut iacvt = false;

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
                        current_color_props.insert(prop);
                    } else {
                        current_color_props.remove(&prop);
                    }
                } else if let Some(tmpl) = outcome.current_color_template {
                    if tmpl == "currentcolor" {
                        current_color_props.insert(prop);
                    } else {
                        current_color_props.remove(&prop);
                    }
                    style.set_current_color_expr(prop, Arc::from(tmpl.as_str()));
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
                    let typed_text = format_computed_property_typed(prop, style, None);
                    if outcome.css_text != typed_text {
                        style.set_text_override(prop, Arc::from(outcome.css_text.as_str()));
                    } else {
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

    if iacvt {
        // CSS Custom Properties Level 1: IACVT 等价于 `unset`（不落回低优先级规则）。
        if prop.is_inherited() {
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
    Ok(())
}

fn initial_style_from_inherited(inherited: &Inherited, dir: CascadeDirection) -> ComputedStyle {
    let mut style = ComputedStyle::initial();
    style.props.direction = dir;
    style.text.color = inherited.color;
    style.color_css = inherited.color_css.clone();
    style.color_system = inherited.color_system;
    style.color_exact = inherited.color_exact;
    style.root_font_size_px = inherited.root_font_size_px;
    style.root_line_height_px = inherited.root_line_height_px;
    style.computed_text_overrides = inherited.inherited_text_overrides.clone();
    style.system_color_props = inherited.inherited_system_colors.clone();
    style.ancestor_container_fonts = inherited.container_fonts.clone();
    style.ancestor_style_containers = inherited.ancestor_style_containers.clone();
    style.parent_custom_props_snapshot = inherited.custom_props.clone();
    style.parent_slots_snapshot = inherited.parent_slots.clone();
    style.has_parent = inherited.from_parent;
    style.text.font_family = inherited.font_family;
    style.text.font_size = inherited.font_size;
    style.text.font_weight = inherited.font_weight;
    style.font_weight_exact = inherited.font_weight_exact;
    style.text.font_style = inherited.font_style;
    style.text.font_stretch = inherited.font_stretch;
    style.text.font_variant_caps = inherited.font_variant_caps;
    style.text.font_variant_numeric = inherited.font_variant_numeric;
    style.text.line_height = inherited.line_height;
    style.line_height_exact = inherited.line_height_exact;
    style.text.letter_spacing = inherited.letter_spacing;
    style.text.word_spacing = inherited.word_spacing;
    style.text.text_align = inherited.text_align;
    style.text.text_indent = inherited.text_indent;
    style.text.text_transform = inherited.text_transform;
    style.text.text_wrap_mode = inherited.text_wrap_mode;
    style.text.text_wrap_style = inherited.text_wrap_style;
    style.text.white_space_collapse = inherited.white_space_collapse;
    style.text.word_break = inherited.word_break;
    style.text.overflow_wrap = inherited.overflow_wrap;
    style.text.hyphens = inherited.hyphens;
    style.text.tab_size = inherited.tab_size;
    style.text.font_smoothing = inherited.font_smoothing;
    style.text.text_underline_offset = inherited.text_underline_offset;
    style.paint.text_shadow = inherited.text_shadow.clone();
    style.paint.accent_color = inherited.accent_color;
    style.paint.caret_color = inherited.caret_color;
    style.paint.fill = inherited.fill;
    style.paint.stroke = inherited.stroke;
    style.paint.stroke_width = inherited.stroke_width;
    style.layout.visibility = inherited.visibility;
    style.props.cursor = inherited.cursor;
    style.props.pointer_events = inherited.pointer_events;
    style.props.forced_color_adjust = inherited.forced_color_adjust;
    style.props.color_scheme = inherited.color_scheme.clone();
    style.props.image_rendering = inherited.image_rendering;
    style.props.scrollbar_color = inherited.scrollbar_color;
    style.props.list_style_type = inherited.list_style_type.clone();
    style.props.list_style_position = inherited.list_style_position;
    style.props.user_select = inherited.user_select;
    style.props.font_feature_settings = inherited.font_feature_settings.clone();
    style.props.font_variation_settings = inherited.font_variation_settings.clone();
    if let Some(leg) = inherited.legacy_justify_items {
        style.layout.justify_items = leg.to_align_val();
        style.legacy_justify_items = Some(leg);
    }
    style
}
