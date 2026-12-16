//! `Resolve` 阶段在 `CapabilityMatrix::CURRENT` 下的前置整表/内联准入校验与上下文相关 CSS-wide 关键字结果核验。
//!
//! 职责单一清晰：
//! 1. 对未经 `CURRENT` 审核的 [`CompiledSheet`]（如经 `FULL_CASCADE` 解析后传入 `Environment::new()`）
//!    在构层与规则匹配之前执行全表面门禁检查（`@layer`、`@keyframes`、`@property`、条件、`selector`、
//!    动态 `container-type` 与声明），任何违规显式返回 [`CapabilityError`]，严禁静默丢弃或绕过；
//! 2. 对未审核内联声明与旧类型化降级声明执行与编译期同源的属性/值准入检查，拒绝任何 `var()`/`attr()`
//!    早于属性支持度判定的短路；
//! 3. 对允许在解析期进入级联的上下文相关 CSS-wide 关键字（`revert-layer`、`inherit` 及继承属性
//!    `cursor` 上的 `unset`/`revert`），在 resolve 落定后核验最终计算值是否落入 S01 排除集合。

use std::sync::Arc;

use zenui_css::parser::RuleCondition;
use zenui_css::value::CssWideKeyword;

use super::capability::{
    CapabilityError, CapabilityMatrix, CapabilityStatus, selector_has_dynamic_condition,
};
use super::capability_motion::check_substituted_s01_animation;
use super::capability_props::standard_property_status;
use super::capability_values::check_property_value;
use super::computed::{ComputedStyle, ContainerTypeVal, CursorVal, DisplayVal, Inherited};
use super::property::{PropertyId, StandardProperty};
use super::property_syntax::check_registered_property_for_current;
use super::sheet::{CompiledSheet, StyleLayers};
use super::shorthand::serialize_css_value_raw;
use super::types::{FixedFactor, FixedPercent, FixedPx, LengthPercentage, SizeValue};
use super::value::Decl;

fn layer_unsupported_error() -> CapabilityError {
    CapabilityError::new(
        "@layer",
        CapabilityStatus::Unsupported {
            reason: "`@layer` cascade layers require the full cascade profile",
            suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
        },
    )
}

fn keyframes_deferred_error(name: &str) -> CapabilityError {
    CapabilityError::new(
        format!("@keyframes {name}"),
        CapabilityStatus::Deferred {
            step: "S06",
            reason: "custom `@keyframes` animations land in step S06",
            suggestion: Some("use built-in `animate-spin` or `animate-pulse` in S01"),
        },
    )
}

fn dynamic_container_type_error(prop: StandardProperty) -> CapabilityError {
    CapabilityError::new(
        prop.css_name(),
        CapabilityStatus::Unsupported {
            reason: "`container-type` cannot be declared conditionally because container queries require a static containment graph",
            suggestion: "declare `container-type` unconditionally on the element; only `container-name` or descendant styles may vary under conditions",
        },
    )
}

fn check_supports_syntax_and_active(
    conditions: &[Arc<RuleCondition>],
) -> Result<bool, CapabilityError> {
    let mut active = true;
    for cond in conditions {
        if let RuleCondition::Supports(sup) = cond.as_ref() {
            // 即使 `@supports` 求值为 false，包含 Tier-C `font-tech()`/`font-format()`/未知括起项的条件
            // 在 `CURRENT` 受限档位解析阶段本就不可进入，必须先于死分支跳过显式报错。
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
            if !CapabilityMatrix::CURRENT.evaluate_supports(sup) {
                active = false;
            }
        }
    }
    Ok(active)
}

/// 在 `CURRENT` 下校验全部输入样式表（已标记 `checked_current` 的样式表走 O(1) 快路径）。
pub(super) fn check_layers_for_current(layers: &StyleLayers<'_>) -> Result<(), CapabilityError> {
    for sheet in layers
        .base
        .iter()
        .chain(layers.components)
        .chain(layers.utilities)
    {
        check_compiled_sheet_for_current(sheet)?;
    }
    Ok(())
}

/// 对未经 `CURRENT` 审核的 [`CompiledSheet`] 执行全表面 fail-closed 准入校验。
pub(super) fn check_compiled_sheet_for_current(
    sheet: &CompiledSheet,
) -> Result<(), CapabilityError> {
    if sheet.data.checked_current {
        return Ok(());
    }
    if !sheet.data.layer_order.is_empty() {
        return Err(layer_unsupported_error());
    }
    for (idx, kf) in sheet.data.keyframes.iter().enumerate() {
        let conds = sheet
            .data
            .keyframe_conditions
            .get(idx)
            .map_or(&[][..], Arc::as_ref);
        if !check_supports_syntax_and_active(conds)? {
            continue;
        }
        for cond in conds {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        return Err(keyframes_deferred_error(&kf.name));
    }

    for prop_rule in &sheet.data.properties {
        if !check_supports_syntax_and_active(&prop_rule.conditions)? {
            continue;
        }
        if prop_rule.layer.is_some() {
            return Err(layer_unsupported_error());
        }
        for cond in prop_rule.conditions.iter() {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        check_registered_property_for_current(&prop_rule.prop)?;
    }

    for rule in &sheet.data.rules {
        if !check_supports_syntax_and_active(&rule.conditions)? {
            continue;
        }
        if rule.layer.is_some() {
            return Err(layer_unsupported_error());
        }
        for cond in rule.conditions.iter() {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        if !rule.match_subject_directly {
            CapabilityMatrix::CURRENT.check_selector_list(&rule.selector)?;
        }
        let has_dynamic = rule
            .conditions
            .iter()
            .any(|c| !matches!(c.as_ref(), RuleCondition::Supports(_)))
            || (!rule.match_subject_directly && selector_has_dynamic_condition(&rule.selector));
        for &decl in rule.decls.iter() {
            if has_dynamic
                && let PropertyId::Standard(
                    std_prop @ (StandardProperty::ContainerType | StandardProperty::Container),
                ) = decl.property
            {
                return Err(dynamic_container_type_error(std_prop));
            }
            check_compiled_decl_for_current(decl, false)?;
        }
    }
    Ok(())
}

/// 在 `FULL_CASCADE` 档位下校验单条未审核内联声明是否应保留进入级联（非法或拒绝属性静默过滤）。
pub(super) fn allows_inline_decl_in_full_cascade(decl: Decl) -> bool {
    let PropertyId::Standard(std_prop) = decl.property else {
        return true;
    };
    if std_prop.is_rejected_in_full_cascade() {
        return false;
    }
    if matches!(decl.value, super::value::Value::Wide(_)) {
        return true;
    }
    let css_val = decl.value.to_css_value();
    let raw_opt = decl.value.raw_var_text();
    super::decl_validate::is_valid_full_cascade_decl(std_prop, &css_val, raw_opt.as_deref())
}

/// 在 `CURRENT` 下校验单条已编译声明（来自未审核样式表、`Decl::parse_inline` 或旧类型化 `InlineDecl::new`）。
///
/// 始终先判定标准属性是否在 S01 支持集合内，再委托 `check_property_value`（旧类型化 `Property::Animation`
/// 走代换后内置动画白名单）；绝不对含 `var()`/`attr()` 的未支持/延后属性提前放行。
pub(super) fn check_compiled_decl_for_current(
    decl: Decl,
    from_legacy_inline: bool,
) -> Result<(), CapabilityError> {
    match decl.property {
        PropertyId::Custom(id) => {
            if let Some(raw) = decl.value.raw_var_text() {
                zenui_css::value::validate_declaration_value_str(&raw, false, true).map_err(
                    |_| {
                        CapabilityError::new(
                            id.as_str(),
                            CapabilityStatus::Unsupported {
                                reason: "malformed `var()` or `attr()` inside custom property value",
                                suggestion: "ensure every nested `var()` and `attr()` has valid syntax",
                            },
                        )
                    },
                )?;
            }
            Ok(())
        }
        PropertyId::Standard(std_prop) => {
            let status = standard_property_status(std_prop);
            if !status.is_supported() {
                return Err(CapabilityError::new(std_prop.css_name(), status));
            }
            let css_val = decl.value.to_css_value();
            let raw = decl
                .value
                .raw_var_text()
                .unwrap_or_else(|| serialize_css_value_raw(&css_val));
            if from_legacy_inline && std_prop == StandardProperty::Animation {
                return check_substituted_s01_animation(&css_val, &raw);
            }
            check_property_value(std_prop, &css_val, &raw)
        }
    }
}

fn has_text_override(style: &ComputedStyle, prop: StandardProperty) -> bool {
    style
        .computed_text_overrides()
        .is_some_and(|map| map.contains_key(&prop))
}

fn is_s01_cursor(cursor: CursorVal) -> bool {
    matches!(
        cursor,
        CursorVal::Default
            | CursorVal::Text
            | CursorVal::Pointer
            | CursorVal::Grab
            | CursorVal::Grabbing
            | CursorVal::ColResize
            | CursorVal::RowResize
            | CursorVal::NotAllowed
    )
}

fn is_s01_inherited_flex_basis(parent_style: Option<&ComputedStyle>) -> bool {
    let Some(parent) = parent_style else {
        return false;
    };
    if has_text_override(parent, StandardProperty::FlexBasis) {
        return false;
    }
    let is_zero_basis = matches!(
        parent.layout.flex_basis,
        SizeValue::Length(LengthPercentage::Px(px)) if px == FixedPx::ZERO
    ) || matches!(
        parent.layout.flex_basis,
        SizeValue::Length(LengthPercentage::Percent(pct)) if pct == FixedPercent::ZERO
    );
    let is_flex_none = parent.layout.flex_basis == SizeValue::Auto
        && parent.layout.flex_grow == FixedFactor::ZERO
        && parent.layout.flex_shrink == FixedFactor::ZERO;
    is_zero_basis || is_flex_none
}

/// 在 `CURRENT` 下校验经上下文相关 CSS-wide 关键字（`revert-layer`、`inherit` 或继承属性上的
/// `unset`/`revert`）落定后的物理槽位结果，防止无下层/无父级时隐式回落到 S01 排除初始值。
pub(super) fn check_resolved_s01_wide_outcome(
    prop: StandardProperty,
    style: &ComputedStyle,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    kw: CssWideKeyword,
) -> Result<(), CapabilityError> {
    let kw_text = match kw {
        CssWideKeyword::Initial => "initial",
        CssWideKeyword::Inherit => "inherit",
        CssWideKeyword::Unset => "unset",
        CssWideKeyword::Revert => "revert",
        CssWideKeyword::RevertLayer => "revert-layer",
    };
    match prop {
        StandardProperty::Display => {
            if matches!(
                style.layout.display,
                DisplayVal::Flex | DisplayVal::Grid | DisplayVal::None
            ) && !has_text_override(style, StandardProperty::Display)
            {
                Ok(())
            } else {
                Err(CapabilityError::new(
                    format!("display: {kw_text}"),
                    CapabilityStatus::Unsupported {
                        reason: "CSS-wide keyword resolved `display` to a value outside ZenUI S01 (`inline`)",
                        suggestion: "provide a lower-layer or parent `display: flex | grid | none`, or declare it explicitly",
                    },
                ))
            }
        }
        StandardProperty::Cursor => {
            let has_inherited_override = inherited
                .inherited_text_overrides
                .as_deref()
                .is_some_and(|map| map.contains_key(&StandardProperty::Cursor))
                || parent_style.is_some_and(|p| has_text_override(p, StandardProperty::Cursor));
            if is_s01_cursor(style.props.cursor)
                && !has_text_override(style, StandardProperty::Cursor)
                && !has_inherited_override
            {
                Ok(())
            } else {
                Err(CapabilityError::new(
                    format!("cursor: {kw_text}"),
                    CapabilityStatus::Unsupported {
                        reason: "CSS-wide keyword resolved `cursor` to `auto` or a non-S01 cursor outside ZenUI's closed `Cursor` vocabulary",
                        suggestion: "inherit from an ancestor with an S01 cursor or declare one of `default`, `text`, `pointer`, `grab`, `grabbing`, `col-resize`, `row-resize`, `not-allowed`",
                    },
                ))
            }
        }
        StandardProperty::ContainerType => {
            if matches!(
                style.props.container_type,
                ContainerTypeVal::InlineSize | ContainerTypeVal::Size
            ) && !has_text_override(style, StandardProperty::ContainerType)
            {
                Ok(())
            } else {
                Err(CapabilityError::new(
                    format!("container-type: {kw_text}"),
                    CapabilityStatus::Deferred {
                        step: "S02",
                        reason: "CSS-wide keyword resolved `container-type` to `normal`, which lands in step S02 (S01 supports `inline-size` and `size`)",
                        suggestion: Some(
                            "provide a lower-layer or parent `inline-size`/`size`, or declare it explicitly",
                        ),
                    },
                ))
            }
        }
        StandardProperty::FlexBasis => {
            let valid = matches!(kw, CssWideKeyword::Inherit)
                && !has_text_override(style, StandardProperty::FlexBasis)
                && is_s01_inherited_flex_basis(parent_style);
            if valid {
                Ok(())
            } else {
                Err(CapabilityError::new(
                    format!("flex: {kw_text}"),
                    CapabilityStatus::Deferred {
                        step: "S02",
                        reason: "CSS-wide keyword resolved `flex-basis` to CSS initial `auto` outside S01 `flex: 1` / `flex: none`, which lands in step S02",
                        suggestion: Some(
                            "provide a lower-layer or parent `flex: 1` / `flex: none`, or declare it explicitly",
                        ),
                    },
                ))
            }
        }
        StandardProperty::TransitionProperty => {
            let valid = !has_text_override(style, StandardProperty::TransitionProperty)
                && style
                    .effects
                    .as_deref()
                    .and_then(|e| e.transition_property.as_deref())
                    .is_some_and(|tp| {
                        CapabilityMatrix::CURRENT
                            .check_declaration_css("transition-property", tp)
                            .is_ok()
                    });
            if valid {
                Ok(())
            } else {
                Err(CapabilityError::new(
                    format!("transition-property: {kw_text}"),
                    CapabilityStatus::Deferred {
                        step: "S06",
                        reason: "CSS-wide keyword resolved `transition-property` to `all` or a non-S01 property list, which lands in step S06",
                        suggestion: Some(
                            "provide a lower-layer or parent S01 `transition-property`, or declare `none` / explicit paint properties",
                        ),
                    },
                ))
            }
        }
        _ => Ok(()),
    }
}
