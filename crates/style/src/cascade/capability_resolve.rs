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
/// 纯静态模式下的 CSS `<declaration-value>` 词法与替换语法校验器（零 `zenui-css-value-parse`）。
///
/// 严格对齐 `validate_declaration_value_str(raw, false, allow_subst)`：
/// 校验字节上限、无 `\0`、`/* ... */` 注释跳过、反斜杠转义、引号闭合与禁止未转义换行（`BadString`）、
/// `()`/`[]`/`{}` 配对平衡与深度上限、禁止顶层 `;` 与 `!`，并在 `allow_subst == false` 时拒绝
/// `var()`/`attr()`、在 `allow_subst == true` 时递归校验嵌套 `var()`/`attr()` 头部与回退值。
#[cfg(not(feature = "runtime-css"))]
pub(crate) fn is_valid_static_declaration_value(raw: &str, allow_subst: bool) -> bool {
    if raw.len() > super::value::MAX_INTERNED_VALUE_BYTES || raw.contains('\0') {
        return false;
    }
    is_valid_static_decl_value_depth(raw, 0, allow_subst)
}

#[cfg(not(feature = "runtime-css"))]
fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() {
                i + 2
            } else {
                bytes.len()
            };
            continue;
        }
        break;
    }
    i
}

#[cfg(not(feature = "runtime-css"))]
fn scan_quoted_string_checked(bytes: &[u8], start: usize) -> Option<usize> {
    let q = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\\' {
            i += 1;
            if i >= bytes.len() {
                return None;
            }
            if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if c == q {
            return Some(i + 1);
        }
        if matches!(c, b'\n' | b'\r' | 0x0C) {
            return None;
        }
        i += 1;
    }
    None
}

#[cfg(not(feature = "runtime-css"))]
fn find_matching_close_paren(bytes: &[u8], open_paren: usize, base_depth: usize) -> Option<usize> {
    let mut stack = vec![b')'];
    let mut i = open_paren + 1;
    while i < bytes.len() && !stack.is_empty() {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() {
                i + 2
            } else {
                bytes.len()
            };
            continue;
        }
        if b == b'"' || b == b'\'' {
            i = scan_quoted_string_checked(bytes, i)?;
            continue;
        }
        if b == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        match b {
            b'(' => {
                if base_depth + stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return None;
                }
                stack.push(b')');
            }
            b'[' => {
                if base_depth + stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return None;
                }
                stack.push(b']');
            }
            b'{' => {
                if base_depth + stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return None;
                }
                stack.push(b'}');
            }
            b')' | b']' | b'}' => {
                if stack.pop() != Some(b) {
                    return None;
                }
                if stack.is_empty() {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(not(feature = "runtime-css"))]
fn validate_static_attr_inner(inner: &str, depth: usize, allow_subst: bool) -> bool {
    use super::value_helpers::{scan_css_ident_decoded, starts_css_ident, starts_css_number};
    let bytes = inner.as_bytes();
    let mut i = skip_ws_and_comments(bytes, 0);
    if i >= bytes.len() || starts_css_number(bytes, i) || !starts_css_ident(bytes, i) {
        return false;
    }
    let mut sink = [0u8; 32];
    let (next_i, _) = scan_css_ident_decoded(bytes, i, &mut sink);
    if next_i < bytes.len() && bytes[next_i] == b'(' {
        return false;
    }
    i = skip_ws_and_comments(bytes, next_i);
    // 可选 `<attr-type>`：`raw-string` / `number` / 单位标识符 / `%` / `type(...)`
    if i < bytes.len() && bytes[i] != b',' {
        if bytes[i] == b'%' {
            i = skip_ws_and_comments(bytes, i + 1);
        } else if !starts_css_number(bytes, i) && starts_css_ident(bytes, i) {
            let mut buf = [0u8; 16];
            let (after_ty, ty_len) = scan_css_ident_decoded(bytes, i, &mut buf);
            if after_ty < bytes.len() && bytes[after_ty] == b'(' {
                let is_type_fn = ty_len.is_some_and(|n| buf[..n].eq_ignore_ascii_case(b"type"));
                if !is_type_fn {
                    return false;
                }
                let Some(close_ty) = find_matching_close_paren(bytes, after_ty, depth) else {
                    return false;
                };
                i = skip_ws_and_comments(bytes, close_ty + 1);
            } else {
                i = skip_ws_and_comments(bytes, after_ty);
            }
        } else {
            return false;
        }
    }
    if i >= bytes.len() {
        return true;
    }
    if bytes[i] != b',' {
        return false;
    }
    is_valid_static_decl_value_depth(&inner[i + 1..], depth, allow_subst)
}

#[cfg(not(feature = "runtime-css"))]
fn is_valid_static_decl_value_depth(raw: &str, initial_depth: usize, allow_subst: bool) -> bool {
    use super::value_helpers::{
        is_css_ident_continue_byte, scan_css_ident_decoded, skip_css_numeric_token,
        starts_css_ident, starts_css_number,
    };
    if initial_depth > zenui_css_ir::value::MAX_VALUE_DEPTH {
        return false;
    }
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<u8> = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = if i + 1 < bytes.len() {
                i + 2
            } else {
                bytes.len()
            };
            continue;
        }
        if b == b'"' || b == b'\'' {
            let Some(next) = scan_quoted_string_checked(bytes, i) else {
                return false;
            };
            i = next;
            continue;
        }
        if b == b'#' || b == b'@' {
            i += 1;
            while i < bytes.len() && is_css_ident_continue_byte(bytes[i]) {
                i += 1;
            }
            continue;
        }
        if starts_css_number(bytes, i) {
            i = skip_css_numeric_token(bytes, i);
            continue;
        }
        if starts_css_ident(bytes, i) {
            let mut buf = [0u8; 16];
            let (next_i, len_opt) = scan_css_ident_decoded(bytes, i, &mut buf);
            if next_i < bytes.len() && bytes[next_i] == b'(' {
                let is_var = len_opt.is_some_and(|n| buf[..n].eq_ignore_ascii_case(b"var"));
                let is_attr = len_opt.is_some_and(|n| buf[..n].eq_ignore_ascii_case(b"attr"));
                if is_var || is_attr {
                    if !allow_subst {
                        return false;
                    }
                    let next_depth = initial_depth + stack.len() + 1;
                    if next_depth > zenui_css_ir::value::MAX_VALUE_DEPTH {
                        return false;
                    }
                    let Some(close) =
                        find_matching_close_paren(bytes, next_i, initial_depth + stack.len())
                    else {
                        return false;
                    };
                    let inner = &raw[next_i + 1..close];
                    if is_var {
                        let ib = inner.as_bytes();
                        let pos = skip_ws_and_comments(ib, 0);
                        if pos >= ib.len()
                            || starts_css_number(ib, pos)
                            || !starts_css_ident(ib, pos)
                        {
                            return false;
                        }
                        let mut nb = [0u8; 8];
                        let (after_name, nlen) = scan_css_ident_decoded(ib, pos, &mut nb);
                        if after_name < ib.len() && ib[after_name] == b'(' {
                            return false;
                        }
                        let valid_custom = match nlen {
                            Some(n) => n >= 3 && nb[0] == b'-' && nb[1] == b'-',
                            None => {
                                inner[pos..after_name].starts_with("--") && after_name - pos >= 3
                            }
                        };
                        if !valid_custom {
                            return false;
                        }
                        let after_ws = skip_ws_and_comments(ib, after_name);
                        if after_ws < ib.len() {
                            if ib[after_ws] != b',' {
                                return false;
                            }
                            if !is_valid_static_decl_value_depth(
                                &inner[after_ws + 1..],
                                next_depth,
                                allow_subst,
                            ) {
                                return false;
                            }
                        }
                    } else if !validate_static_attr_inner(inner, next_depth, allow_subst) {
                        return false;
                    }
                    i = close + 1;
                    continue;
                }
                if initial_depth + stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return false;
                }
                stack.push(b')');
                i = next_i + 1;
                continue;
            }
            i = next_i;
            continue;
        }
        match b {
            b';' | b'!' if stack.is_empty() => return false,
            b'(' => {
                if initial_depth + stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return false;
                }
                stack.push(b')');
            }
            b'[' => {
                if initial_depth + stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return false;
                }
                stack.push(b']');
            }
            b'{' => {
                if initial_depth + stack.len() >= zenui_css_ir::value::MAX_VALUE_DEPTH {
                    return false;
                }
                stack.push(b'}');
            }
            b')' | b']' | b'}' if stack.pop() != Some(b) => return false,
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
        let invalid = !is_valid_static_declaration_value(raw, true);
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
