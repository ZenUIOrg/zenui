//! CSS Values 5 `attr()` 记号解析、嵌套 `var()`/`attr()` 求值、依赖提取与 `attr()` 污点 `<url>` 安全拦截。

use std::collections::HashSet;

use zenui_css::lexer::{CssToken, Span, SpannedToken, tokenize};
use zenui_css::value::{parse_value, validate_declaration_value_str};

use super::calc_eval::format_css_number;
use super::facts::{Facts, ResolveError};
use super::property::{CustomPropId, PropertyId};
use super::property_syntax::matches_public_syntax_runtime;
use super::resolve::{MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_custom::{CustomLookup, CustomResolver};
use super::resolve_var::{
    SubstitutedText, TokenSafeWriter, escape_css_string_literal, find_matching_paren,
    has_real_var_or_attr_token, split_var_args, substitute_resolved_vars_with_attrs,
};
use super::sheet::PropertySyntax;

/// 快速检测原始文本是否包含 ASCII 大小写无关的 `attr(`（零堆分配）。
pub(crate) fn contains_attr_call_ascii(s: &str) -> bool {
    s.as_bytes()
        .windows(5)
        .any(|w| w.eq_ignore_ascii_case(b"attr("))
}

#[derive(Clone, Copy)]
pub(crate) enum AttrKind<'a> {
    Legacy,
    RawString,
    Number,
    Unit(&'a str),
    TypeSyntax(&'a str),
    UnknownUnit,
}

/// 标准属性代换路径中单个 `attr(...)` 调用的求值结果。
pub(crate) enum StandardAttrOutcome<'a> {
    /// 属性值命中并转换成功（可能已执行内部嵌套 `var()`/`attr()` 替换）。
    Present(String),
    /// 传统 `attr(name)` 在缺失且无回退时返回空字符串字面量 `""`。
    EmptyString,
    /// 回退分支存在且为空串。
    EmptyFallback,
    /// 需要走该 `attr(...)` 自身的回退分支。
    Fallback(&'a str),
    /// 语法非法或转换失败且无回退（IACVT）。
    Invalid,
    /// 命中以指定属性名为入口的纯 `attr()` 环：跳过环内回退，冒泡至该入口 `attr()` 再触发其回退。
    Cycle(String),
}

/// 自定义属性固定点归约路径中单个 `attr(...)` 调用的求值结果。
pub(crate) enum CustomAttrOutcome<'a> {
    /// 属性值包含尚未就绪的 `Pending` 自定义属性依赖，本步保持 `attr(...)` 原样等待/建图。
    Pending,
    /// 属性值命中并转换成功。
    Present(String),
    /// 传统 `attr(name)` 缺失且无回退，产出 `""`。
    EmptyString,
    /// 触发回退，替换为空串。
    EmptyFallback,
    /// 触发回退，替换为回退原串（保留其中 `var()`/`attr()` 供后续固定点步骤归约）。
    Fallback(&'a str),
    /// 无回退且内部缺失主题令牌（记录根因名供 `strict_theme_tokens` 透传）。
    MissingTheme(String),
    /// 语法非法或转换失败且无回退。
    Invalid,
}

fn is_known_attr_unit(lower: &str) -> bool {
    matches!(
        lower,
        "px" | "em"
            | "rem"
            | "ex"
            | "rex"
            | "cap"
            | "rcap"
            | "ch"
            | "rch"
            | "ic"
            | "ric"
            | "lh"
            | "rlh"
            | "vw"
            | "vh"
            | "vi"
            | "vb"
            | "vmin"
            | "vmax"
            | "svw"
            | "svh"
            | "svi"
            | "svb"
            | "svmin"
            | "svmax"
            | "lvw"
            | "lvh"
            | "lvi"
            | "lvb"
            | "lvmin"
            | "lvmax"
            | "dvw"
            | "dvh"
            | "dvi"
            | "dvb"
            | "dvmin"
            | "dvmax"
            | "cqw"
            | "cqh"
            | "cqi"
            | "cqb"
            | "cqmin"
            | "cqmax"
            | "cm"
            | "mm"
            | "q"
            | "in"
            | "pt"
            | "pc"
            | "deg"
            | "rad"
            | "grad"
            | "turn"
            | "s"
            | "ms"
            | "hz"
            | "khz"
            | "dpi"
            | "dpcm"
            | "dppx"
            | "x"
            | "fr"
            | "%"
    )
}

pub(crate) fn parse_attr_header<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
) -> Option<(&'a str, AttrKind<'a>, Option<&'a str>)> {
    let mut i = 0;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let CssToken::Ident(attr_name) = &inner.get(i)?.token else {
        return None;
    };
    i += 1;
    while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
        i += 1;
    }
    let kind = match inner.get(i).map(|t| &t.token) {
        Some(CssToken::Ident(ty)) => {
            i += 1;
            while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
                i += 1;
            }
            let lower = ty.to_ascii_lowercase();
            if lower == "raw-string" {
                AttrKind::RawString
            } else if lower == "number" {
                AttrKind::Number
            } else if is_known_attr_unit(&lower) {
                AttrKind::Unit(ty.as_str())
            } else {
                // CSS Values 5 将旧 `string` 改名为 `raw-string`；其余单个未知标识符（含 `string`/`foo`）
                // 语法上合法但转换恒失败（有回退走回退，无回退为 guaranteed-invalid / IACVT）。
                AttrKind::UnknownUnit
            }
        }
        Some(CssToken::Delim('%')) => {
            i += 1;
            while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
                i += 1;
            }
            AttrKind::Unit("%")
        }
        Some(CssToken::Function(f)) if f.eq_ignore_ascii_case("type") => {
            let close_idx = find_matching_paren(inner, i)?;
            let start = inner[i].span.offset + inner[i].span.len;
            let end = inner[close_idx].span.offset;
            let syntax_str = src.get(start..end)?.trim();
            i = close_idx + 1;
            while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
                i += 1;
            }
            AttrKind::TypeSyntax(syntax_str)
        }
        _ => AttrKind::Legacy,
    };
    let fallback_raw = if i < inner.len() {
        if !matches!(inner[i].token, CssToken::Comma) {
            return None;
        }
        let after_comma = inner[i].span.offset + inner[i].span.len;
        let end = inner
            .last()
            .map(|t| t.span.offset + t.span.len)
            .unwrap_or(after_comma);
        Some(src[after_comma..end].trim())
    } else {
        None
    };
    Some((attr_name.as_str(), kind, fallback_raw))
}

/// 按 CSS Values 5 记号流规则解析 `attr(name <attr-unit> | number)` 数值：
/// 注释剥离后首个记号必须紧接就是有限 `<number-token>`（拒绝 `/*c*/ 10`、` 10` 等前导空白记号），
/// 尾部仅允许零或多个空白记号（接受 `/*c*/10`、`10 /*c*/`）。
fn parse_attr_finite_number(attr_val: &str) -> Option<f64> {
    let tokens = tokenize(attr_val).ok()?;
    let (first, rest) = tokens.split_first()?;
    let CssToken::Number { value, .. } = first.token else {
        return None;
    };
    if !rest.iter().all(|t| matches!(t.token, CssToken::Whitespace)) {
        return None;
    }
    value.is_finite().then_some(value)
}

pub(crate) fn eval_attr_number_value(attr_val: &str) -> Option<String> {
    parse_attr_finite_number(attr_val).map(format_css_number)
}

pub(crate) fn eval_attr_unit_value(attr_val: &str, unit: &str) -> Option<String> {
    let value = parse_attr_finite_number(attr_val)?;
    Some(format!(
        "{}{}",
        format_css_number(value),
        unit.to_ascii_lowercase()
    ))
}

fn is_single_css_wide_keyword(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let non_ws: Vec<&SpannedToken> = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace))
        .collect();
    let [
        SpannedToken {
            token: CssToken::Ident(id),
            ..
        },
    ] = non_ws.as_slice()
    else {
        return false;
    };
    matches!(
        id.to_ascii_lowercase().as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer"
    )
}

fn syntax_contains_url(root: &PropertySyntax) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node {
            PropertySyntax::Url => return true,
            PropertySyntax::Union(items) => stack.extend(items.iter()),
            PropertySyntax::Multiplier(inner, _) => stack.push(inner),
            _ => {}
        }
    }
    false
}

pub(crate) fn parse_allowed_attr_syntax(syntax_str: &str) -> Option<Option<PropertySyntax>> {
    if syntax_str == "*" {
        return Some(None);
    }
    let syntax = PropertySyntax::parse(syntax_str)?;
    if syntax_contains_url(&syntax) {
        return None;
    }
    Some(Some(syntax))
}

fn finish_attr_type_syntax(substituted: &str, syntax: Option<&PropertySyntax>) -> Option<String> {
    let trimmed = substituted.trim();
    validate_declaration_value_str(trimmed, false, false).ok()?;
    if is_single_css_wide_keyword(trimmed) {
        // CSS Values 5 `attr(... type(<syntax>))`（含 `type(*)`）在嵌套替换后拒绝 CSS-wide 关键字，
        // 触发回退或 guaranteed-invalid，避免属性值伪造级联回滚指令。
        return None;
    }
    let Some(syntax) = syntax else {
        return Some(trimmed.to_owned());
    };
    let parsed = parse_value(trimmed).ok()?;
    matches_public_syntax_runtime(syntax, &parsed, trimmed).then(|| trimmed.to_owned())
}

/// 在标准属性 `var()`/`attr()` 替换期求值单个 `attr(...)` 调用：
/// 仅 `type(<syntax>)` / `type(*)` 对属性值执行嵌套 `var()`/`attr()` 替换与环检测。
#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_attr_in_standard_prop<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: bool,
    for_font_size: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
) -> Result<StandardAttrOutcome<'a>, ResolveError> {
    let Some((attr_name, kind, fallback_raw)) = parse_attr_header(src, inner) else {
        return Ok(StandardAttrOutcome::Invalid);
    };
    if let Some(fb) = fallback_raw
        && validate_declaration_value_str(fb, false, true).is_err()
    {
        return Ok(StandardAttrOutcome::Invalid);
    }
    let take_fallback = |fb: Option<&'a str>| match fb {
        Some("") => StandardAttrOutcome::EmptyFallback,
        Some(f) => StandardAttrOutcome::Fallback(f),
        None => StandardAttrOutcome::Invalid,
    };
    let present = facts.subject().and_then(|n| n.attr(attr_name));
    match kind {
        AttrKind::Legacy => {
            if let Some(attr_val) = present {
                return Ok(StandardAttrOutcome::Present(escape_css_string_literal(
                    attr_val,
                )));
            }
            Ok(match fallback_raw {
                Some("") => StandardAttrOutcome::EmptyFallback,
                Some(fb) => StandardAttrOutcome::Fallback(fb),
                None => StandardAttrOutcome::EmptyString,
            })
        }
        AttrKind::RawString => {
            if let Some(attr_val) = present {
                return Ok(StandardAttrOutcome::Present(escape_css_string_literal(
                    attr_val,
                )));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::Number => {
            if let Some(attr_val) = present
                && let Some(converted) = eval_attr_number_value(attr_val)
            {
                return Ok(StandardAttrOutcome::Present(converted));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::Unit(unit) => {
            if let Some(attr_val) = present
                && let Some(converted) = eval_attr_unit_value(attr_val, unit)
            {
                return Ok(StandardAttrOutcome::Present(converted));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::TypeSyntax(syntax_str) => {
            let Some(parsed_syntax) = parse_allowed_attr_syntax(syntax_str) else {
                return Ok(take_fallback(fallback_raw));
            };
            let Some(attr_val) = present else {
                return Ok(take_fallback(fallback_raw));
            };
            if active_attrs.iter().any(|a| a == attr_name) {
                return Ok(StandardAttrOutcome::Cycle(attr_name.to_owned()));
            }
            let trimmed = attr_val.trim();
            if validate_declaration_value_str(trimmed, false, true).is_err() {
                return Ok(take_fallback(fallback_raw));
            }
            let sub_text = if has_real_var_or_attr_token(trimmed) {
                active_attrs.push(attr_name.to_owned());
                let inner_strict = strict_missing && fallback_raw.is_none();
                let res = substitute_resolved_vars_with_attrs(
                    trimmed,
                    custom,
                    facts,
                    inner_strict,
                    for_font_size,
                    active_attrs,
                    depth + 1,
                );
                active_attrs.pop();
                match res? {
                    StandardSubOutcome::Value(SubstitutedText { text, .. }) => text,
                    StandardSubOutcome::Invalid => return Ok(take_fallback(fallback_raw)),
                    StandardSubOutcome::Cycle(entry) => {
                        if entry == attr_name {
                            return Ok(take_fallback(fallback_raw));
                        }
                        return Ok(StandardAttrOutcome::Cycle(entry));
                    }
                }
            } else {
                trimmed.to_owned()
            };
            match finish_attr_type_syntax(&sub_text, parsed_syntax.as_ref()) {
                Some(converted) => Ok(StandardAttrOutcome::Present(converted)),
                None => Ok(take_fallback(fallback_raw)),
            }
        }
        AttrKind::UnknownUnit => Ok(take_fallback(fallback_raw)),
    }
}

/// 标准属性内部替换结果（在 `resolve_var` 与 `resolve_attr` 之间传递环入口信息）。
pub(crate) enum StandardSubOutcome {
    Value(SubstitutedText),
    Invalid,
    Cycle(String),
}

enum CustomInnerSub {
    Pending,
    Value(String),
    MissingTheme(String),
    Invalid,
    Cycle(String),
}

#[allow(clippy::too_many_arguments)]
fn substitute_inside_attr_custom(
    input: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    strict_missing: bool,
    from_theme: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
) -> Result<CustomInnerSub, ResolveError> {
    if depth > MAX_VAR_DEPTH {
        return Err(ResolveError::EvalDepthExceeded {
            property: "attr()".to_owned(),
        });
    }
    if !has_real_var_or_attr_token(input) {
        return Ok(CustomInnerSub::Value(input.to_owned()));
    }
    let Ok(tokens) = tokenize(input) else {
        return Ok(CustomInnerSub::Invalid);
    };
    let mut writer = TokenSafeWriter::with_capacity(input.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(CustomInnerSub::Invalid);
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(input, inner) else {
                return Ok(CustomInnerSub::Invalid);
            };
            match lookup_var(&var_name) {
                CustomLookup::Pending => return Ok(CustomInnerSub::Pending),
                CustomLookup::Valid { value, .. } => writer.push_substituted(&value),
                lookup_fail @ (CustomLookup::GuaranteedInvalid | CustomLookup::Missing(_)) => {
                    if let Some(fb_raw) = fb {
                        match substitute_inside_attr_custom(
                            fb_raw,
                            facts,
                            lookup_var,
                            strict_missing,
                            from_theme,
                            active_attrs,
                            depth + 1,
                        )? {
                            CustomInnerSub::Value(s) => {
                                if !s.is_empty() {
                                    writer.push_substituted(&s);
                                }
                            }
                            other => return Ok(other),
                        }
                    } else if let CustomLookup::Missing(missing_name) = lookup_fail {
                        if from_theme {
                            return Ok(CustomInnerSub::MissingTheme(missing_name));
                        }
                        if strict_missing {
                            return Err(ResolveError::MissingThemeToken { name: missing_name });
                        }
                        return Ok(CustomInnerSub::Invalid);
                    } else {
                        return Ok(CustomInnerSub::Invalid);
                    }
                }
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded { property: var_name });
            }
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(CustomInnerSub::Invalid);
            };
            let inner = &tokens[i + 1..close_idx];
            match eval_attr_in_custom_step_inner(
                input,
                inner,
                facts,
                lookup_var,
                strict_missing,
                from_theme,
                active_attrs,
                depth + 1,
            )? {
                CustomInnerAttr::Pending => return Ok(CustomInnerSub::Pending),
                CustomInnerAttr::Present(rep) => writer.push_substituted(&rep),
                CustomInnerAttr::EmptyString => writer.push_substituted("\"\""),
                CustomInnerAttr::EmptyFallback => {}
                CustomInnerAttr::Fallback(fb_raw) => {
                    match substitute_inside_attr_custom(
                        fb_raw,
                        facts,
                        lookup_var,
                        strict_missing,
                        from_theme,
                        active_attrs,
                        depth + 1,
                    )? {
                        CustomInnerSub::Value(s) => {
                            if !s.is_empty() {
                                writer.push_substituted(&s);
                            }
                        }
                        other => return Ok(other),
                    }
                }
                CustomInnerAttr::MissingTheme(m) => return Ok(CustomInnerSub::MissingTheme(m)),
                CustomInnerAttr::Invalid => return Ok(CustomInnerSub::Invalid),
                CustomInnerAttr::Cycle(entry) => return Ok(CustomInnerSub::Cycle(entry)),
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded {
                    property: "attr()".to_owned(),
                });
            }
            i = close_idx + 1;
            continue;
        }
        writer.push_literal(
            &tok.token,
            &input[tok.span.offset..tok.span.offset + tok.span.len],
        );
        if writer.len() > MAX_VAR_EXPANDED_BYTES {
            return Err(ResolveError::EvalDepthExceeded {
                property: "attr()".to_owned(),
            });
        }
        i += 1;
    }
    Ok(CustomInnerSub::Value(writer.into_string()))
}

enum CustomInnerAttr<'a> {
    Pending,
    Present(String),
    EmptyString,
    EmptyFallback,
    Fallback(&'a str),
    MissingTheme(String),
    Invalid,
    Cycle(String),
}

#[allow(clippy::too_many_arguments)]
fn eval_attr_in_custom_step_inner<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    strict_missing: bool,
    from_theme: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
) -> Result<CustomInnerAttr<'a>, ResolveError> {
    let Some((attr_name, kind, fallback_raw)) = parse_attr_header(src, inner) else {
        return Ok(CustomInnerAttr::Invalid);
    };
    if let Some(fb) = fallback_raw
        && validate_declaration_value_str(fb, false, true).is_err()
    {
        return Ok(CustomInnerAttr::Invalid);
    }
    let take_fallback = |fb: Option<&'a str>| match fb {
        Some("") => CustomInnerAttr::EmptyFallback,
        Some(f) => CustomInnerAttr::Fallback(f),
        None => CustomInnerAttr::Invalid,
    };
    let present = facts.subject().and_then(|n| n.attr(attr_name));
    match kind {
        AttrKind::Legacy => {
            if let Some(attr_val) = present {
                return Ok(CustomInnerAttr::Present(escape_css_string_literal(
                    attr_val,
                )));
            }
            Ok(match fallback_raw {
                Some("") => CustomInnerAttr::EmptyFallback,
                Some(fb) => CustomInnerAttr::Fallback(fb),
                None => CustomInnerAttr::EmptyString,
            })
        }
        AttrKind::RawString => {
            if let Some(attr_val) = present {
                return Ok(CustomInnerAttr::Present(escape_css_string_literal(
                    attr_val,
                )));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::Number => {
            if let Some(attr_val) = present
                && let Some(converted) = eval_attr_number_value(attr_val)
            {
                return Ok(CustomInnerAttr::Present(converted));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::Unit(unit) => {
            if let Some(attr_val) = present
                && let Some(converted) = eval_attr_unit_value(attr_val, unit)
            {
                return Ok(CustomInnerAttr::Present(converted));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::TypeSyntax(syntax_str) => {
            let Some(parsed_syntax) = parse_allowed_attr_syntax(syntax_str) else {
                return Ok(take_fallback(fallback_raw));
            };
            let Some(attr_val) = present else {
                return Ok(take_fallback(fallback_raw));
            };
            if active_attrs.iter().any(|a| a == attr_name) {
                return Ok(CustomInnerAttr::Cycle(attr_name.to_owned()));
            }
            let trimmed = attr_val.trim();
            if validate_declaration_value_str(trimmed, false, true).is_err() {
                return Ok(take_fallback(fallback_raw));
            }
            let sub_text = if has_real_var_or_attr_token(trimmed) {
                active_attrs.push(attr_name.to_owned());
                let inner_strict = strict_missing && fallback_raw.is_none();
                let res = substitute_inside_attr_custom(
                    trimmed,
                    facts,
                    lookup_var,
                    inner_strict,
                    from_theme,
                    active_attrs,
                    depth + 1,
                );
                active_attrs.pop();
                match res? {
                    CustomInnerSub::Pending => return Ok(CustomInnerAttr::Pending),
                    CustomInnerSub::Value(text) => text,
                    CustomInnerSub::MissingTheme(m) => {
                        if fallback_raw.is_some() {
                            return Ok(take_fallback(fallback_raw));
                        }
                        return Ok(CustomInnerAttr::MissingTheme(m));
                    }
                    CustomInnerSub::Invalid => return Ok(take_fallback(fallback_raw)),
                    CustomInnerSub::Cycle(entry) => {
                        if entry == attr_name {
                            return Ok(take_fallback(fallback_raw));
                        }
                        return Ok(CustomInnerAttr::Cycle(entry));
                    }
                }
            } else {
                trimmed.to_owned()
            };
            match finish_attr_type_syntax(&sub_text, parsed_syntax.as_ref()) {
                Some(converted) => Ok(CustomInnerAttr::Present(converted)),
                None => Ok(take_fallback(fallback_raw)),
            }
        }
        AttrKind::UnknownUnit => Ok(take_fallback(fallback_raw)),
    }
}

/// 在自定义属性固定点归约单步中求值顶层 `attr(...)` 调用。
#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_attr_in_custom_step<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    strict_missing: bool,
    from_theme: bool,
    steps: usize,
) -> Result<CustomAttrOutcome<'a>, ResolveError> {
    let mut active_attrs = Vec::new();
    match eval_attr_in_custom_step_inner(
        src,
        inner,
        facts,
        lookup_var,
        strict_missing,
        from_theme,
        &mut active_attrs,
        steps,
    )? {
        CustomInnerAttr::Pending => Ok(CustomAttrOutcome::Pending),
        CustomInnerAttr::Present(s) => Ok(CustomAttrOutcome::Present(s)),
        CustomInnerAttr::EmptyString => Ok(CustomAttrOutcome::EmptyString),
        CustomInnerAttr::EmptyFallback => Ok(CustomAttrOutcome::EmptyFallback),
        CustomInnerAttr::Fallback(fb) => Ok(CustomAttrOutcome::Fallback(fb)),
        CustomInnerAttr::MissingTheme(m) => Ok(CustomAttrOutcome::MissingTheme(m)),
        CustomInnerAttr::Invalid | CustomInnerAttr::Cycle(_) => Ok(CustomAttrOutcome::Invalid),
    }
}

/// 提取 `raw` 中当前处于活跃求值路径的 `Pending` 自定义属性目标（同时穿透 `var()` 与 `attr(... type(...))`），
/// 使跨 `attr()` 的自定义属性循环（如 `--a: attr(data-x type(*), 50px)` + `data-x="var(--a)"`）纳入 Tarjan SCC。
pub(crate) fn extract_active_pending_targets(
    raw: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
) -> Vec<CustomPropId> {
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    let mut active_attrs: Vec<String> = Vec::new();
    collect_pending_targets(
        raw,
        facts,
        lookup_var,
        &mut active_attrs,
        &mut out,
        &mut seen,
        0,
    );
    out
}

fn collect_pending_targets(
    raw: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    active_attrs: &mut Vec<String>,
    out: &mut Vec<CustomPropId>,
    seen: &mut HashSet<CustomPropId>,
    depth: usize,
) {
    if depth > MAX_VAR_DEPTH || !has_real_var_or_attr_token(raw) {
        return;
    }
    let Ok(tokens) = tokenize(raw) else {
        return;
    };
    let mut i = 0;
    while i < tokens.len() {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, fb)) = split_var_args(raw, inner) {
                match lookup_var(&var_name) {
                    CustomLookup::Pending => {
                        if let Ok(PropertyId::Custom(cid)) =
                            PropertyId::try_from_css_name(&var_name)
                            && seen.insert(cid)
                        {
                            out.push(cid);
                        }
                    }
                    CustomLookup::Valid { .. } => {}
                    CustomLookup::GuaranteedInvalid | CustomLookup::Missing(_) => {
                        if let Some(fb_raw) = fb {
                            collect_pending_targets(
                                fb_raw,
                                facts,
                                lookup_var,
                                active_attrs,
                                out,
                                seen,
                                depth + 1,
                            );
                        }
                    }
                }
            }
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("attr")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            let inner = &tokens[i + 1..close_idx];
            if let Some((attr_name, kind, fb_raw)) = parse_attr_header(raw, inner)
                && let AttrKind::TypeSyntax(syntax_str) = kind
                && parse_allowed_attr_syntax(syntax_str).is_some()
                && let Some(attr_val) = facts.subject().and_then(|n| n.attr(attr_name))
                && !active_attrs.iter().any(|a| a == attr_name)
            {
                let trimmed = attr_val.trim();
                if validate_declaration_value_str(trimmed, false, true).is_ok() {
                    active_attrs.push(attr_name.to_owned());
                    collect_pending_targets(
                        trimmed,
                        facts,
                        lookup_var,
                        active_attrs,
                        out,
                        seen,
                        depth + 1,
                    );
                    active_attrs.pop();
                } else if let Some(fb) = fb_raw {
                    collect_pending_targets(
                        fb,
                        facts,
                        lookup_var,
                        active_attrs,
                        out,
                        seen,
                        depth + 1,
                    );
                }
            }
            i = close_idx + 1;
            continue;
        }
        i += 1;
    }
}

fn span_overlaps_any(span: Span, tainted_spans: &[(usize, usize)]) -> bool {
    let start = span.offset;
    let end = span.offset.saturating_add(span.len);
    tainted_spans.iter().any(|&(s, e)| start < e && s < end)
}

/// W3C CSS Values 5 `attr()` 污点 `<url>` 安全拦截：
/// 若已替换文本中的任意 `url(...)` / `src(...)` 记号或 `image-set()` / `-webkit-image-set()` 选项的
/// 首个 `<string>` URL 记号与任一 `attr()` 污点字节区间相交，则整条消费属性在计算值期失效（IACVT）。
pub(crate) fn has_attr_tainted_url(text: &str, tainted_spans: &[(usize, usize)]) -> bool {
    if tainted_spans.is_empty() {
        return false;
    }
    let Ok(tokens) = tokenize(text) else {
        // 携带污点区间且词法化失败时按 fail-closed 拦截。
        return true;
    };
    for i in 0..tokens.len() {
        match &tokens[i].token {
            CssToken::Url(_) => {
                if span_overlaps_any(tokens[i].span, tainted_spans) {
                    return true;
                }
            }
            CssToken::Function(name)
                if name.eq_ignore_ascii_case("url") || name.eq_ignore_ascii_case("src") =>
            {
                let end_idx = find_matching_paren(&tokens, i).unwrap_or(tokens.len() - 1);
                if tokens[i..=end_idx]
                    .iter()
                    .any(|t| span_overlaps_any(t.span, tainted_spans))
                {
                    return true;
                }
            }
            CssToken::Function(name)
                if name.eq_ignore_ascii_case("image-set")
                    || name.eq_ignore_ascii_case("-webkit-image-set") =>
            {
                let close_idx = find_matching_paren(&tokens, i).unwrap_or(tokens.len());
                let mut depth = 0usize;
                let mut at_option_start = true;
                for tok in &tokens[i + 1..close_idx] {
                    if depth == 0 {
                        match tok.token {
                            CssToken::Comma => {
                                at_option_start = true;
                                continue;
                            }
                            CssToken::Whitespace => continue,
                            _ => {
                                if at_option_start {
                                    at_option_start = false;
                                    if matches!(tok.token, CssToken::String(_))
                                        && span_overlaps_any(tok.span, tainted_spans)
                                    {
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                    match tok.token {
                        CssToken::Function(_)
                        | CssToken::LeftParen
                        | CssToken::LeftBracket
                        | CssToken::LeftBrace => depth += 1,
                        CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                            depth = depth.saturating_sub(1);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    false
}
