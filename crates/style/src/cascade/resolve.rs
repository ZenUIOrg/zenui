//! CSS 级联决胜与计算样式求值引擎（`Resolve` 阶段核心）。
//!
//! 严格按 CSS 依赖拓扑顺序执行：
//! 1. 规则与条件化 `@property` 匹配，产出携带完整 [`CascadeKey`] 的候选集合；
//! 2. 自定义属性（`--*`）求值、DFS 循环检测与记号级 `var()` 代换（含合法空值与
//!    guaranteed-invalid 区分）；
//! 3. `direction` 求值（不受 `all` 简写影响，可使用 `var()` 与 `inherit`）；
//! 4. 按 `direction` 统一展开简写与映射逻辑属性到物理长手，处理 `revert` / `revert-layer`；
//! 5. `font-size` 求值（仅绝对单位乘 `text_scale`，杜绝 `rem`/`em` 双重缩放）并完成
//!    依赖 `em` 的已注册 `@property` 长度绝对化；
//! 6. `color` 求值（自身 `currentColor` 取父级计算色）与其余全部物理长手求值；
//! 7. used-value 修正（`border-style: none|hidden` 边框宽度归零与 `forced-colors` 强制配色）。

use std::collections::BTreeMap;
use std::sync::Arc;

use zenui_css::parser::parse_inline_style;
use zenui_css::value::{CssValue, CssWideKeyword};

use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::computed::{ComputedStyle, CustomPropValue, Inherited};
use super::facts::{Environment, Facts, ResolveError};
use super::matcher::{conditions_active, match_selector_list};
use super::property::{CustomPropId, PropertyId, StandardProperty};
use super::resolve_apply::apply_standard_longhand;
use super::resolve_apply_eval::{eval_font_size, format_computed_property_default};
use super::resolve_custom::{CustomResolver, resolve_direction, substitute_resolved_vars};
use super::sheet::{
    CascadeKey, CascadeSpecificity, CompiledSheet, RegisteredProperty, StyleLayers,
};
use super::shorthand::{
    ExpandedDecl, expand_shorthand_after_var, expand_to_physical, serialize_css_value_raw,
};
use super::types::{CascadeDirection, FixedPx, ForcedColorAdjust, ForcedColorsPref};
use super::value::{CascadeSystemColor, Decl, css_value_contains_var};
use super::{Importance, Origin};

/// `var()` 嵌套展开最大深度（防止指数级展开 DoS）。
pub(crate) const MAX_VAR_DEPTH: usize = 64;

/// 单次 `var()` 展开结果的最大字节上限（防止 "billion laughs" 自定义属性炸弹）。
pub(crate) const MAX_VAR_EXPANDED_BYTES: usize = 65_536;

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
    /// 读取指定 CSS 属性（标准属性或 `--*` 自定义属性）的规范计算值字符串。
    ///
    /// 若该属性本次未由任何规则写入，标准属性返回其从 [`ComputedStyle`] 派生的
    /// 初始或继承计算值，自定义属性返回空串 `""`。
    pub fn computed_value(&self, property: &str) -> String {
        if let Some(entry) = self.properties.get(property) {
            return entry.value.clone();
        }
        match PropertyId::try_from_css_name(property) {
            Ok(PropertyId::Standard(std_prop)) => {
                format_computed_property_default(std_prop, &self.style, None)
            }
            Ok(PropertyId::Custom(cid)) => {
                if let Some(ref slots) = self.style.slots
                    && let Some(val) = slots.values.get(&cid)
                {
                    return val.as_valid().unwrap_or("").trim().to_owned();
                }
                if let Some(ref custom) = self.style.custom
                    && let Some(val) = custom.values.get(&cid)
                {
                    return val.as_valid().unwrap_or("").trim().to_owned();
                }
                String::new()
            }
            Err(_) => String::new(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct RawCandidate {
    pub(crate) key: CascadeKey,
    pub(crate) origin: Origin,
    pub(crate) decl: Decl,
    pub(crate) label: Option<String>,
}

#[derive(Clone)]
struct PhysicalCandidate {
    key: CascadeKey,
    origin: Origin,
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
    // 阶段 1：收集活动 `@property` 与全部命中规则声明。
    let mut prop_defs: BTreeMap<CustomPropId, RegisteredProperty> = BTreeMap::new();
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
            facts,
            env,
            &mut prop_defs,
            &mut raw_custom,
            &mut raw_standard,
            &mut matched_specificity,
            record_trace,
        );
    }

    // Inline 声明
    for (idx, inline) in layers.inline.iter().enumerate() {
        let Some(decl) = inline.to_cascade_decl() else {
            continue;
        };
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
            idx as u32,
        );
        let cand = RawCandidate {
            key,
            origin: Origin::Inline,
            decl,
            label: None,
        };
        match decl.property {
            PropertyId::Custom(id) => raw_custom.entry(id).or_default().push(cand),
            PropertyId::Standard(_) => raw_standard.push(cand),
        }
    }

    // 阶段 2：求值自定义属性（DFS 循环检测 + 记号级 `var()`/`attr()` 代换，延迟 `em` 绝对化）。
    let mut custom_state =
        CustomResolver::new(&prop_defs, &raw_custom, facts, inherited, parent_style, env);
    custom_state.resolve_all()?;

    // 阶段 3：求值 `direction`（独立于 `all` 简写，可使用 `var()` 与 `inherit`）。
    let direction_cands: Vec<RawCandidate> = raw_standard
        .iter()
        .filter(|c| c.decl.property == PropertyId::Standard(StandardProperty::Direction))
        .cloned()
        .collect();
    let resolved_dir = resolve_direction(&direction_cands, &custom_state, inherited, env)?;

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
                    origin: cand.origin,
                    expanded,
                    label: cand.label.clone(),
                });
        }
    }

    // 初始化 `ComputedStyle`：CSS 初始值 + 继承属性来自 `inherited`。
    let mut style = initial_style_from_inherited(inherited, resolved_dir);

    let mut prop_traces: BTreeMap<String, PropertyTrace> = BTreeMap::new();
    let mut exact_colors: BTreeMap<StandardProperty, EvaluatedColor> = BTreeMap::new();

    // 阶段 5：求值 `font-size`（仅绝对单位乘 `text_scale`，不重复缩放 `rem`/`em`/`%`）。
    let font_size_ctx = CalcContext {
        root_font_size_px: env.scaled_root_font_size().to_f64_px(),
        elem_font_size_px: inherited.font_size.to_f64_px(),
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: true,
    };
    let parent_eval_color = parent_evaluated_color(inherited, env);
    let color_ctx_for_color = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: env.system_colors,
        calc: font_size_ctx,
    };
    if let Some(cands) = physical_slots.get(&StandardProperty::FontSize) {
        eval_physical_slot(
            StandardProperty::FontSize,
            cands,
            &mut style,
            &custom_state,
            &font_size_ctx,
            &color_ctx_for_color,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &mut exact_colors,
            &mut prop_traces,
            record_trace,
        )?;
    }

    // 阶段 5b：用当前元素最终 `font-size` 完成依赖 `em` 的已注册 `@property` 绝对化。
    let elem_calc_ctx = CalcContext {
        root_font_size_px: env.scaled_root_font_size().to_f64_px(),
        elem_font_size_px: style.text.font_size.to_f64_px(),
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        text_scale: env.text_scale.to_f64(),
        scale_absolute_lengths: false,
    };
    custom_state.finalize_em_typed(&elem_calc_ctx, &color_ctx_for_color);

    // 阶段 6：求值 `color`（自身 `currentColor` 及 `color-mix(..., currentColor, ...)` 取父级计算色）。
    let color_ctx_self_color = ColorEvalCtx {
        current_color: parent_eval_color,
        system_colors: env.system_colors,
        calc: elem_calc_ctx,
    };
    if let Some(cands) = physical_slots.get(&StandardProperty::Color) {
        eval_physical_slot(
            StandardProperty::Color,
            cands,
            &mut style,
            &custom_state,
            &elem_calc_ctx,
            &color_ctx_self_color,
            facts,
            inherited,
            parent_style,
            env,
            resolved_dir,
            &mut exact_colors,
            &mut prop_traces,
            record_trace,
        )?;
    }
    let resolved_color = exact_colors
        .get(&StandardProperty::Color)
        .copied()
        .unwrap_or(parent_eval_color);
    if !matches!(
        resolved_color,
        EvaluatedColor::Srgb { .. } | EvaluatedColor::System(_, _)
    ) {
        style.color_css = Some(Arc::from(resolved_color.to_css_string().as_str()));
    } else {
        style.color_css = None;
    }
    // CSS 初始值：`border-color`、`text-decoration-color` 与 `outline-color` 默认取 `currentColor`。
    let cur_rgba = resolved_color.to_rgba8();
    style.paint.border_color = super::types::BoxEdges::all(cur_rgba);
    style.text.text_decoration_color = cur_rgba;
    style.paint.outline_color = cur_rgba;

    let color_ctx = ColorEvalCtx {
        current_color: resolved_color,
        system_colors: env.system_colors,
        calc: elem_calc_ctx,
    };

    // 阶段 6b：按确定性属性枚举顺序求值其余所有物理长手。
    for (&prop, cands) in &physical_slots {
        if prop == StandardProperty::FontSize || prop == StandardProperty::Color {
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
            &mut exact_colors,
            &mut prop_traces,
            record_trace,
        )?;
    }

    // 阶段 7：Used-value 修正（`border-style: none|hidden` 归零边框宽度 + `forced-colors` 强制系统色）。
    apply_border_style_width_zeroing(&mut style, &mut prop_traces, record_trace);
    apply_forced_colors(
        &mut style,
        inherited,
        env,
        &mut exact_colors,
        &mut prop_traces,
        record_trace,
    );

    // 写入自定义属性槽位与追踪表
    custom_state.commit_into_style(&mut style, &mut prop_traces, record_trace);

    Ok(ResolveTrace {
        style,
        matched_specificity,
        properties: prop_traces,
    })
}

#[allow(clippy::too_many_arguments)]
fn collect_origin_sheets(
    origin: Origin,
    sheets: &[&CompiledSheet],
    facts: &Facts,
    env: &Environment,
    prop_defs: &mut BTreeMap<CustomPropId, RegisteredProperty>,
    raw_custom: &mut BTreeMap<CustomPropId, Vec<RawCandidate>>,
    raw_standard: &mut Vec<RawCandidate>,
    matched_specificity: &mut BTreeMap<String, CascadeSpecificity>,
    record_trace: bool,
) {
    for (sheet_idx, sheet) in sheets.iter().enumerate() {
        for prop_rule in &sheet.data.properties {
            if conditions_active(&prop_rule.conditions, facts, env) {
                prop_defs.insert(prop_rule.prop.name, prop_rule.prop.clone());
            }
        }
        for rule in &sheet.data.rules {
            if !conditions_active(&rule.conditions, facts, env) {
                continue;
            }
            let Some(spec) = match_selector_list(&rule.selector, facts, env) else {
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
                let layer_rank = sheet
                    .data
                    .layer_ranks
                    .rank_for(rule.layer.as_deref(), importance);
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
                    origin,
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

/// 按 CSS Cascade 5 全序选择胜出候选并展开 `revert` / `revert-layer` 回退链。
pub(crate) fn select_winner_index<T>(
    items: &[T],
    key_of: impl Fn(&T) -> CascadeKey,
    origin_of: impl Fn(&T) -> Origin,
    wide_of: impl Fn(&T) -> Option<CssWideKeyword>,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| key_of(&items[i]));

    let mut pos = order.len();
    while pos > 0 {
        pos -= 1;
        let idx = order[pos];
        match wide_of(&items[idx]) {
            Some(CssWideKeyword::RevertLayer) => {
                let cur_key = key_of(&items[idx]);
                let cur_bucket = (cur_key.origin_importance, cur_key.layer_rank);
                while pos > 0 {
                    let prev_key = key_of(&items[order[pos - 1]]);
                    if (prev_key.origin_importance, prev_key.layer_rank) == cur_bucket {
                        pos -= 1;
                    } else {
                        break;
                    }
                }
            }
            Some(CssWideKeyword::Revert) => {
                let cur_origin = origin_of(&items[idx]);
                if cur_origin == Origin::Base {
                    return None;
                }
                // Author（Components / Utilities / Inline，含普通与 !important）一律回退到 Base。
                while pos > 0 && origin_of(&items[order[pos - 1]]) != Origin::Base {
                    pos -= 1;
                }
            }
            _ => return Some(idx),
        }
    }
    None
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
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) -> Result<(), ResolveError> {
    let win_idx = select_winner_index(
        cands,
        |c| c.key,
        |c| c.origin,
        |c| match &c.expanded {
            ExpandedDecl::Direct {
                value: CssValue::Wide(kw),
                ..
            } => Some(*kw),
            _ => None,
        },
    );
    let mut matched: Vec<String> = if record_trace {
        let mut m: Vec<String> = cands.iter().filter_map(|c| c.label.clone()).collect();
        m.sort();
        m.dedup();
        m
    } else {
        Vec::new()
    };

    let Some(idx) = win_idx else {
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
    let mut missing_strict_var: Option<String> = None;

    let resolved_css_val: Option<CssValue> = match &winner.expanded {
        ExpandedDecl::Direct {
            value,
            raw_var_text,
            ..
        } => {
            if css_value_contains_var(value) {
                let raw = raw_var_text
                    .clone()
                    .unwrap_or_else(|| serialize_css_value_raw(value));
                let mut lookup = |name: &str| -> Option<String> {
                    if let Ok(PropertyId::Custom(id)) = PropertyId::try_from_css_name(name)
                        && let CustomPropValue::Valid(s) = custom.value_of(id)
                    {
                        return Some(s);
                    }
                    if env.strict_theme_tokens && !custom.is_registered_name(name) {
                        missing_strict_var.get_or_insert_with(|| name.to_owned());
                    }
                    None
                };
                match substitute_resolved_vars(&raw, &mut lookup, 0)? {
                    Some(sub) => {
                        let decl_str = format!("{}: {}", prop.css_name(), sub);
                        parse_inline_style(&decl_str)
                            .ok()
                            .and_then(|mut v| (v.len() == 1).then(|| v.remove(0).value))
                    }
                    None => {
                        if let Some(name) = missing_strict_var.take() {
                            return Err(ResolveError::MissingThemeToken { name });
                        }
                        None
                    }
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
            let mut lookup = |name: &str| -> Option<String> {
                if let Ok(PropertyId::Custom(id)) = PropertyId::try_from_css_name(name)
                    && let CustomPropValue::Valid(s) = custom.value_of(id)
                {
                    return Some(s);
                }
                if env.strict_theme_tokens && !custom.is_registered_name(name) {
                    missing_strict_var.get_or_insert_with(|| name.to_owned());
                }
                None
            };
            match substitute_resolved_vars(raw_text, &mut lookup, 0)? {
                Some(sub) => expand_shorthand_after_var(*shorthand, &sub, dir)
                    .and_then(|pairs| pairs.into_iter().find(|(p, _)| *p == prop).map(|(_, v)| v)),
                None => {
                    if let Some(name) = missing_strict_var.take() {
                        return Err(ResolveError::MissingThemeToken { name });
                    }
                    None
                }
            }
        }
    };

    let mut applied_text: Option<String> = None;
    match resolved_css_val {
        Some(CssValue::Wide(CssWideKeyword::Initial)) => {
            reset_property_to_initial(prop, style, color_ctx.current_color, exact_colors);
            applied_text = Some(format_computed_property_default(
                prop,
                style,
                exact_colors.get(&prop).copied(),
            ));
        }
        Some(CssValue::Wide(CssWideKeyword::Inherit)) => {
            copy_property_from_parent(prop, style, inherited, parent_style, env, exact_colors);
            applied_text = Some(format_computed_property_default(
                prop,
                style,
                exact_colors.get(&prop).copied(),
            ));
        }
        Some(CssValue::Wide(CssWideKeyword::Unset)) => {
            if prop.is_inherited() {
                copy_property_from_parent(prop, style, inherited, parent_style, env, exact_colors);
            } else {
                reset_property_to_initial(prop, style, color_ctx.current_color, exact_colors);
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
                prop,
                &val,
                style,
                calc_ctx,
                color_ctx,
                facts,
                env,
                inherited.font_weight,
            )? {
                if let Some(c) = outcome.color {
                    exact_colors.insert(prop, c);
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
            copy_property_from_parent(prop, style, inherited, parent_style, env, exact_colors);
        } else {
            reset_property_to_initial(prop, style, color_ctx.current_color, exact_colors);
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
    style.text.font_family = inherited.font_family;
    style.text.font_size = inherited.font_size;
    style.text.font_weight = inherited.font_weight;
    style.text.font_style = inherited.font_style;
    style.text.font_stretch = inherited.font_stretch;
    style.text.font_variant_numeric = inherited.font_variant_numeric;
    style.text.line_height = inherited.line_height;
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
    style.props.font_feature_settings = inherited.font_feature_settings.clone();
    style.props.font_variation_settings = inherited.font_variation_settings.clone();
    style
}

fn parent_evaluated_color(inherited: &Inherited, env: &Environment) -> EvaluatedColor {
    if let Some(ref css) = inherited.color_css
        && let Ok(parsed) = parse_inline_style(&format!("color: {css}"))
        && let Some(decl) = parsed.first()
    {
        let ctx = ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(inherited.color),
            system_colors: env.system_colors,
            calc: CalcContext {
                root_font_size_px: env.scaled_root_font_size().to_f64_px(),
                elem_font_size_px: inherited.font_size.to_f64_px(),
                viewport_width_px: env.viewport_width.to_f64_px(),
                viewport_height_px: env.viewport_height.to_f64_px(),
                text_scale: env.text_scale.to_f64(),
                scale_absolute_lengths: false,
            },
        };
        if let Some(c) = eval_css_color(&decl.value, &ctx) {
            return c;
        }
    }
    EvaluatedColor::from_rgba8(inherited.color)
}

fn reset_property_to_initial(
    prop: StandardProperty,
    style: &mut ComputedStyle,
    current_color: EvaluatedColor,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
) {
    use StandardProperty as P;
    let init = ComputedStyle::initial();
    let cur = current_color.to_rgba8();
    exact_colors.remove(&prop);
    match prop {
        P::Color => style.text.color = init.text.color,
        P::BackgroundColor => style.paint.background_color = init.paint.background_color,
        P::BorderTopColor => {
            style.paint.border_color.top = cur;
            exact_colors.insert(prop, current_color);
        }
        P::BorderRightColor => {
            style.paint.border_color.right = cur;
            exact_colors.insert(prop, current_color);
        }
        P::BorderBottomColor => {
            style.paint.border_color.bottom = cur;
            exact_colors.insert(prop, current_color);
        }
        P::BorderLeftColor => {
            style.paint.border_color.left = cur;
            exact_colors.insert(prop, current_color);
        }
        P::OutlineColor => {
            style.paint.outline_color = cur;
            exact_colors.insert(prop, current_color);
        }
        P::TextDecorationColor => {
            style.text.text_decoration_color = cur;
            exact_colors.insert(prop, current_color);
        }
        P::Width => style.layout.width = init.layout.width,
        P::Height => style.layout.height = init.layout.height,
        P::MaxWidth => style.layout.max_width = init.layout.max_width,
        P::MaxHeight => style.layout.max_height = init.layout.max_height,
        P::MinWidth => style.layout.min_width = init.layout.min_width,
        P::MinHeight => style.layout.min_height = init.layout.min_height,
        P::PaddingTop => style.layout.padding.top = init.layout.padding.top,
        P::PaddingRight => style.layout.padding.right = init.layout.padding.right,
        P::PaddingBottom => style.layout.padding.bottom = init.layout.padding.bottom,
        P::PaddingLeft => style.layout.padding.left = init.layout.padding.left,
        P::MarginTop => style.layout.margin.top = init.layout.margin.top,
        P::MarginRight => style.layout.margin.right = init.layout.margin.right,
        P::MarginBottom => style.layout.margin.bottom = init.layout.margin.bottom,
        P::MarginLeft => style.layout.margin.left = init.layout.margin.left,
        P::BackgroundImage => style.paint.background_image = None,
        P::BoxShadow => style.paint.box_shadow = None,
        P::FontSize => style.text.font_size = init.text.font_size,
        P::FontWeight => style.text.font_weight = init.text.font_weight,
        P::Display => style.layout.display = init.layout.display,
        P::Opacity => style.paint.opacity = init.paint.opacity,
        P::Visibility => style.layout.visibility = init.layout.visibility,
        _ => {}
    }
}

fn copy_property_from_parent(
    prop: StandardProperty,
    style: &mut ComputedStyle,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
) {
    use StandardProperty as P;
    match prop {
        P::Color => {
            style.text.color = inherited.color;
            exact_colors.insert(prop, parent_evaluated_color(inherited, env));
        }
        P::FontSize => style.text.font_size = inherited.font_size,
        P::FontWeight => style.text.font_weight = inherited.font_weight,
        P::FontFamily => style.text.font_family = inherited.font_family,
        P::LineHeight => style.text.line_height = inherited.line_height,
        P::Visibility => style.layout.visibility = inherited.visibility,
        P::Cursor => style.props.cursor = inherited.cursor,
        P::PointerEvents => style.props.pointer_events = inherited.pointer_events,
        P::ForcedColorAdjust => style.props.forced_color_adjust = inherited.forced_color_adjust,
        _ => {
            if let Some(parent) = parent_style {
                match prop {
                    P::BackgroundColor => {
                        style.paint.background_color = parent.paint.background_color
                    }
                    P::BorderTopColor => {
                        style.paint.border_color.top = parent.paint.border_color.top
                    }
                    P::BorderRightColor => {
                        style.paint.border_color.right = parent.paint.border_color.right
                    }
                    P::BorderBottomColor => {
                        style.paint.border_color.bottom = parent.paint.border_color.bottom
                    }
                    P::BorderLeftColor => {
                        style.paint.border_color.left = parent.paint.border_color.left
                    }
                    P::TextDecorationLine => {
                        style.text.text_decoration_line = parent.text.text_decoration_line
                    }
                    P::TextDecorationColor => {
                        style.text.text_decoration_color = parent.text.text_decoration_color
                    }
                    P::TextDecorationStyle => {
                        style.text.text_decoration_style = parent.text.text_decoration_style
                    }
                    P::PaddingTop => style.layout.padding.top = parent.layout.padding.top,
                    P::PaddingRight => style.layout.padding.right = parent.layout.padding.right,
                    P::PaddingBottom => style.layout.padding.bottom = parent.layout.padding.bottom,
                    P::PaddingLeft => style.layout.padding.left = parent.layout.padding.left,
                    _ => {}
                }
            }
        }
    }
}

/// CSS 盒模型 used-value 修正：任意一侧 `border-style` 为 `none` 或 `hidden` 时该侧宽度归零。
fn apply_border_style_width_zeroing(
    style: &mut ComputedStyle,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) {
    let sides = [
        (
            style.paint.border_style.top,
            &mut style.layout.border_width.top,
            "border-top-width",
        ),
        (
            style.paint.border_style.right,
            &mut style.layout.border_width.right,
            "border-right-width",
        ),
        (
            style.paint.border_style.bottom,
            &mut style.layout.border_width.bottom,
            "border-bottom-width",
        ),
        (
            style.paint.border_style.left,
            &mut style.layout.border_width.left,
            "border-left-width",
        ),
    ];
    for (st, width, name) in sides {
        if st.suppresses_border_width() {
            *width = FixedPx::ZERO;
            if record_trace && let Some(tr) = traces.get_mut(name) {
                tr.value = "0px".to_owned();
            }
        }
    }
}

/// CSS Color Adjust Level 1 强制配色（`forced-colors: active`）used-value 系统色覆盖。
fn apply_forced_colors(
    style: &mut ComputedStyle,
    inherited: &Inherited,
    env: &Environment,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) {
    if env.forced_colors != ForcedColorsPref::Active
        || style.props.forced_color_adjust == ForcedColorAdjust::None
    {
        return;
    }
    let palette = env.system_colors;
    let color_eval = exact_colors.get(&StandardProperty::Color).copied();
    let fg_sys = color_eval
        .and_then(EvaluatedColor::system_kind)
        .unwrap_or(CascadeSystemColor::CanvasText);

    if style.props.forced_color_adjust == ForcedColorAdjust::PreserveParentColor {
        style.text.color = inherited.color;
    } else if !color_eval.is_some_and(EvaluatedColor::is_system) {
        style.text.color = palette.canvas_text;
        style.color_css = None;
        let forced = EvaluatedColor::System(CascadeSystemColor::CanvasText, palette.canvas_text);
        exact_colors.insert(StandardProperty::Color, forced);
        if record_trace && let Some(tr) = traces.get_mut("color") {
            tr.value = forced.to_css_string();
        }
    }

    // `background-color` 取配对反色并保留原 alpha 通道（透明底保持透明）。
    let bg_eval = exact_colors
        .get(&StandardProperty::BackgroundColor)
        .copied();
    if !bg_eval.is_some_and(EvaluatedColor::is_system) {
        let orig_alpha = style.paint.background_color.alpha();
        if orig_alpha > 0 {
            let bg_rgba = palette.paired_background(fg_sys).with_alpha(orig_alpha);
            style.paint.background_color = bg_rgba;
            let forced = EvaluatedColor::from_rgba8(bg_rgba);
            exact_colors.insert(StandardProperty::BackgroundColor, forced);
            if record_trace && let Some(tr) = traces.get_mut("background-color") {
                tr.value = forced.to_css_string();
            }
        }
    }

    // 边框、轮廓与文字装饰色：非系统色覆盖为 `CanvasText`（保留透明 alpha）。
    let border_slots = [
        (
            StandardProperty::BorderTopColor,
            &mut style.paint.border_color.top,
        ),
        (
            StandardProperty::BorderRightColor,
            &mut style.paint.border_color.right,
        ),
        (
            StandardProperty::BorderBottomColor,
            &mut style.paint.border_color.bottom,
        ),
        (
            StandardProperty::BorderLeftColor,
            &mut style.paint.border_color.left,
        ),
        (
            StandardProperty::OutlineColor,
            &mut style.paint.outline_color,
        ),
        (
            StandardProperty::TextDecorationColor,
            &mut style.text.text_decoration_color,
        ),
    ];
    for (prop, field) in border_slots {
        let eval = exact_colors.get(&prop).copied();
        if !eval.is_some_and(EvaluatedColor::is_system) {
            let alpha = field.alpha();
            if alpha > 0 {
                let forced_rgba = palette.canvas_text.with_alpha(alpha);
                *field = forced_rgba;
                let forced = EvaluatedColor::from_rgba8(forced_rgba);
                exact_colors.insert(prop, forced);
                if record_trace && let Some(tr) = traces.get_mut(prop.css_name()) {
                    tr.value = forced.to_css_string();
                }
            }
        }
    }

    // 强制配色下阴影置空。
    if style.paint.box_shadow.is_some() {
        style.paint.box_shadow = None;
        if record_trace && let Some(tr) = traces.get_mut("box-shadow") {
            tr.value = "none".to_owned();
        }
    }
    if style.paint.text_shadow.is_some() {
        style.paint.text_shadow = None;
        if record_trace && let Some(tr) = traces.get_mut("text-shadow") {
            tr.value = "none".to_owned();
        }
    }
}
