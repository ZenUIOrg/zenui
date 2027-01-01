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

#[cfg(feature = "runtime-css")]
use std::collections::HashSet;
#[cfg(feature = "runtime-css")]
use std::sync::Arc;

#[cfg(feature = "runtime-css")]
use zenui_css_ir::parser::RuleCondition;
use zenui_css_ir::value::CssWideKeyword;

use super::capability::{
    CapabilityError, CapabilityStatus, RuleTargetContext, check_target_property_constraints,
};
#[cfg(feature = "runtime-css")]
use super::capability::{CapabilityMatrix, layer_unsupported_error};
use super::capability_props::standard_property_status;
use super::capability_values::check_property_value;
use super::computed::{ComputedStyle, CursorVal, DisplayVal, Inherited};
#[cfg(feature = "runtime-css")]
use super::property::PropertyId;
use super::property::StandardProperty;
#[cfg(feature = "runtime-css")]
use super::property_syntax::check_registered_property_for_current;
#[cfg(feature = "runtime-css")]
use super::sheet::{CompiledSheet, StyleLayers};
use super::shorthand::serialize_css_value_raw;
#[cfg(feature = "runtime-css")]
use super::value::Decl;

#[cfg(feature = "runtime-css")]
pub(super) fn check_supports_syntax_and_active(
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

/// `CURRENT` 运行期复核缓存：跨同次 resolve 的未审核样式表与内联声明按
/// `(ValuePoolId, PropertyId, RuleTargetContext)` 去重，并复用最近一次序列化的无原文池项，
/// 杜绝多条声明复用同一池条目引发的 `O(N × M)` 重复序列化与重复值树遍历。
#[cfg(feature = "runtime-css")]
#[derive(Default)]
pub(super) struct CurrentDeclMemo {
    checked: HashSet<(u32, PropertyId, u8)>,
    last_raw: Option<(u32, String)>,
}

#[cfg(feature = "runtime-css")]
#[inline]
fn target_ctx_bits(ctx: RuleTargetContext) -> u8 {
    u8::from(ctx.has_dynamic_condition) | (u8::from(ctx.targets_generated_pseudo) << 1)
}

/// 在 `CURRENT` 下校验全部输入样式表（已标记 `checked_current` 的样式表走 O(1) 快路径）。
#[cfg(feature = "runtime-css")]
pub(super) fn check_layers_for_current(layers: &StyleLayers<'_>) -> Result<(), CapabilityError> {
    let mut memo = CurrentDeclMemo::default();
    for sheet in layers
        .base
        .iter()
        .chain(layers.components)
        .chain(layers.utilities)
    {
        check_compiled_sheet_for_current_with_memo(sheet, &mut memo)?;
    }
    Ok(())
}

/// 对未经 `CURRENT` 审核的 [`CompiledSheet`] 执行全表面 fail-closed 准入校验。
#[cfg(feature = "runtime-css")]
fn check_compiled_sheet_for_current_with_memo(
    sheet: &CompiledSheet,
    memo: &mut CurrentDeclMemo,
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
        if sheet
            .data
            .keyframe_layers
            .get(idx)
            .and_then(|l| l.as_ref())
            .is_some()
        {
            return Err(layer_unsupported_error());
        }
        for cond in conds {
            CapabilityMatrix::CURRENT.check_rule_condition(cond.as_ref())?;
        }
        for stop in kf.stops.iter() {
            for &decl in stop.decls.iter() {
                check_compiled_decl_for_current_memoized(decl, RuleTargetContext::INLINE, memo)?;
            }
        }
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
        let target_ctx = RuleTargetContext::from_rule(
            &rule.conditions,
            &rule.selector,
            rule.match_subject_directly,
        );
        for &decl in rule.decls.iter() {
            check_compiled_decl_for_current_memoized(decl, target_ctx, memo)?;
        }
    }
    Ok(())
}

/// 在 `FULL_CASCADE` 档位下校验单条未审核内联声明是否应保留进入级联（非法或拒绝属性静默过滤）。
#[cfg(feature = "runtime-css")]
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
    let css_val = decl.value.to_css_value_cow();
    let raw_opt = decl.value.raw_var_text_ref();
    super::decl_validate::is_valid_full_cascade_decl(std_prop, &css_val, raw_opt)
}

/// 在 `CURRENT` 下校验单条已编译声明（来自未审核样式表或内联 `Decl`）。
///
/// 始终先判定标准属性是否在 S01 支持集合内，再委托 `check_property_value`；
/// 绝不对含 `var()`/`attr()` 的未支持/延后属性提前放行。
#[cfg(not(feature = "runtime-css"))]
fn is_balanced_custom_raw_value(raw: &str) -> bool {
    if raw.len() > super::value::MAX_INTERNED_VALUE_BYTES || raw.contains('\0') {
        return false;
    }
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<u8> = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                        continue;
                    }
                    if bytes[i] == q {
                        closed = true;
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return false;
                }
                continue;
            }
            b'(' => {
                if stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return false;
                }
                stack.push(b')');
            }
            b'[' => {
                if stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return false;
                }
                stack.push(b']');
            }
            b'{' => {
                if stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return false;
                }
                stack.push(b'}');
            }
            b')' | b']' | b'}' if stack.pop() != Some(bytes[i]) => return false,
            _ => {}
        }
        i += 1;
    }
    stack.is_empty()
}

pub(super) fn check_custom_decl_raw_for_current(
    prop_name: &str,
    raw_opt: Option<&str>,
) -> Result<(), CapabilityError> {
    if let Some(raw) = raw_opt {
        #[cfg(feature = "runtime-css")]
        let invalid =
            zenui_css_value_parse::value::validate_declaration_value_str(raw, false, true).is_err();
        #[cfg(not(feature = "runtime-css"))]
        let invalid = !is_balanced_custom_raw_value(raw);
        if invalid {
            return Err(CapabilityError::new(
                prop_name,
                CapabilityStatus::Unsupported {
                    reason: crate::cascade::capability::cap_reason!(
                        "malformed `var()` or `attr()` inside custom property value"
                    ),
                    suggestion: crate::cascade::capability::cap_hint!(
                        "ensure every nested `var()` and `attr()` has valid syntax"
                    ),
                },
            ));
        }
    }
    Ok(())
}

pub(super) fn check_standard_decl_header_for_current(
    std_prop: StandardProperty,
    target_ctx: RuleTargetContext,
) -> Result<(), CapabilityError> {
    let status = standard_property_status(std_prop);
    if !status.is_supported() {
        return Err(CapabilityError::new(std_prop.css_name(), status));
    }
    check_target_property_constraints(std_prop, target_ctx)
}

pub(super) fn check_standard_decl_parts_for_current(
    std_prop: StandardProperty,
    css_val: &zenui_css_ir::value::CssValue,
    raw_opt: Option<&str>,
    target_ctx: RuleTargetContext,
) -> Result<(), CapabilityError> {
    check_standard_decl_header_for_current(std_prop, target_ctx)?;
    let raw_owned;
    let raw = match raw_opt {
        Some(r) => r,
        None => {
            raw_owned = serialize_css_value_raw(css_val);
            raw_owned.as_str()
        }
    };
    check_property_value(std_prop, css_val, raw)
}

#[cfg(feature = "runtime-css")]
pub(super) fn check_compiled_decl_for_current_memoized(
    decl: Decl,
    target_ctx: RuleTargetContext,
    memo: &mut CurrentDeclMemo,
) -> Result<(), CapabilityError> {
    let pool_key = decl
        .value
        .pool_id_raw()
        .map(|pid| (pid, decl.property, target_ctx_bits(target_ctx)));
    if let Some(key) = pool_key
        && memo.checked.contains(&key)
    {
        return Ok(());
    }
    match decl.property {
        PropertyId::Custom(id) => {
            let raw = decl.value.raw_var_text_ref();
            check_custom_decl_raw_for_current(id.as_str(), raw)?;
            if let Some(author) = decl.value.author_custom_text_ref()
                && raw != Some(author)
            {
                check_custom_decl_raw_for_current(id.as_str(), Some(author))?;
            }
        }
        PropertyId::Standard(std_prop) => {
            check_standard_decl_header_for_current(std_prop, target_ctx)?;
            let css_val = decl.value.to_css_value_cow();
            if let Some(raw) = decl.value.raw_var_text_ref() {
                check_property_value(std_prop, &css_val, raw)?;
            } else if let Some((pid, _, _)) = pool_key {
                let raw = match memo.last_raw {
                    Some((last_pid, ref cached)) if last_pid == pid => cached.as_str(),
                    _ => {
                        let s = serialize_css_value_raw(&css_val);
                        memo.last_raw = Some((pid, s));
                        memo.last_raw.as_ref().expect("just inserted").1.as_str()
                    }
                };
                check_property_value(std_prop, &css_val, raw)?;
            } else {
                let raw_owned = serialize_css_value_raw(&css_val);
                check_property_value(std_prop, &css_val, raw_owned.as_str())?;
            }
        }
    }
    if let Some(key) = pool_key {
        memo.checked.insert(key);
    }
    Ok(())
}

fn has_text_override(style: &ComputedStyle, prop: StandardProperty) -> bool {
    style
        .computed_text_overrides()
        .is_some_and(|map| map.contains_key(&prop))
}

fn is_supported_cursor(cursor: CursorVal) -> bool {
    matches!(
        cursor,
        CursorVal::Auto
            | CursorVal::Default
            | CursorVal::None
            | CursorVal::Help
            | CursorVal::Pointer
            | CursorVal::Progress
            | CursorVal::Wait
            | CursorVal::Crosshair
            | CursorVal::Text
            | CursorVal::VerticalText
            | CursorVal::Move
            | CursorVal::NoDrop
            | CursorVal::NotAllowed
            | CursorVal::Grab
            | CursorVal::Grabbing
            | CursorVal::AllScroll
            | CursorVal::ColResize
            | CursorVal::RowResize
            | CursorVal::NResize
            | CursorVal::EResize
            | CursorVal::SResize
            | CursorVal::WResize
            | CursorVal::NeResize
            | CursorVal::NwResize
            | CursorVal::SeResize
            | CursorVal::SwResize
            | CursorVal::EwResize
            | CursorVal::NsResize
            | CursorVal::NeswResize
            | CursorVal::NwseResize
            | CursorVal::ZoomIn
            | CursorVal::ZoomOut
    )
}

/// 在 `CURRENT` 下校验经上下文相关 CSS-wide 关键字（`revert`、`revert-layer`、`inherit`
/// 或继承属性上的 `unset`）落定后的物理槽位结果，防止无下层/无父级时隐式回落到排除初始值。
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
                DisplayVal::Block
                    | DisplayVal::FlowRoot
                    | DisplayVal::Flex
                    | DisplayVal::Grid
                    | DisplayVal::None
            ) && !has_text_override(style, StandardProperty::Display)
            {
                Ok(())
            } else {
                Err(CapabilityError::new(
                    format!("display: {kw_text}"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "CSS-wide keyword resolved `display` to an inline or unsupported display mode (`inline`)"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "provide a lower-layer/base or parent `display: block | flow-root | flex | grid | none`, or declare it explicitly (use `flex w-fit` for shrink-to-content flex)"
                        ),
                    },
                ))
            }
        }
        StandardProperty::Cursor => {
            let has_inherited_override = inherited
                .inherited_text_overrides()
                .is_some_and(|map| map.contains_key(&StandardProperty::Cursor))
                || parent_style.is_some_and(|p| has_text_override(p, StandardProperty::Cursor));
            if is_supported_cursor(style.props.cursor)
                && !has_text_override(style, StandardProperty::Cursor)
                && !has_inherited_override
            {
                Ok(())
            } else {
                Err(CapabilityError::new(
                    format!("cursor: {kw_text}"),
                    CapabilityStatus::Unsupported {
                        reason: crate::cascade::capability::cap_reason!(
                            "CSS-wide keyword resolved `cursor` to a non-supported cursor keyword"
                        ),
                        suggestion: crate::cascade::capability::cap_hint!(
                            "declare a standard CSS cursor keyword such as `auto`, `default`, `text`, `pointer`, `grab`, `grabbing`, `ew-resize`, `ns-resize`, `col-resize`, `row-resize`, or `not-allowed`"
                        ),
                    },
                ))
            }
        }
        _ => Ok(()),
    }
}
