//! CSS Values 5 `attr()` 记号解析、嵌套 `var()`/`attr()` 求值、依赖提取与 `attr()` 污点 `<url>` 安全拦截。

use std::collections::HashSet;

use zenui_css_value_parse::lexer::{CssToken, Span, SpannedToken, tokenize};
use zenui_css_value_parse::value::{parse_value, validate_declaration_value_str};

use super::calc_eval::format_css_number;
use super::facts::{Facts, ResolveError, StrictMissing};
use super::property::CustomPropId;
use super::property_syntax::{matches_public_syntax_runtime, parse_attr_type_syntax_tokens};
use super::resolve::{MAX_SUBST_STEPS, MAX_VAR_DEPTH, MAX_VAR_EXPANDED_BYTES};
use super::resolve_custom::{CustomLookup, CustomResolver};
use super::resolve_var::{
    SubstitutedText, TokenSafeWriter, find_matching_paren, has_real_var_or_attr_token,
    sanitize_css_nul, sanitized_css_nul_len, split_var_args, substitute_resolved_vars_with_attrs,
    try_escape_css_string_literal_bounded,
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
    TypeSyntax(&'a [SpannedToken]),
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
    /// 需要走该 `attr(...)` 自身的回退分支（携带属性名以便在回退期间继续保持环检测栈）。
    Fallback {
        attr_name: &'a str,
        fallback: &'a str,
    },
    /// 语法非法或转换失败且无回退（IACVT）。
    Invalid,
    /// 命中以指定属性名为入口的纯 `attr()` 环：跳过环内回退，冒泡至该入口 `attr()` 再触发其回退。
    Cycle(String),
}

/// 自定义属性固定点归约路径中单个 `attr(...)` 调用的求值结果。
pub(crate) enum CustomAttrOutcome {
    /// 属性值或回退分支包含尚未就绪的 `Pending` 自定义属性依赖（携带具体阻塞目标 ID 供精确建图与进度守卫）。
    Pending(Vec<CustomPropId>),
    /// 求值完成，产出替换文本及是否附加 `attr()` 污点（遵循空回退不染污语义）。
    Resolved { value: String, attr_tainted: bool },
    /// 无回退且内部缺失主题令牌（记录根因名供 `strict_theme_tokens` 透传）。
    MissingTheme(String),
    /// 语法非法或转换失败且无回退。
    Invalid,
}

/// 活跃依赖探测阶段对 `attr(... type(<syntax>))` 属性值求值结果的分类。
pub(crate) enum AttrActiveProbe {
    /// 属性值成功通过内部代换与语法校验，应收集属性值内的活跃变量。
    Succeeded,
    /// 属性值失败或在本 `attr()` 处触发回退，应收集回退分支内的活跃变量。
    Fallback,
    /// 命中外层 `attr()` 环，跳过本层回退并交由外层 `attr()` 处理。
    BubbleCycle,
}

/// 消耗 1 步共享代换预算；归零时返回 [`ResolveError::EvalDepthExceeded`]。
pub(crate) fn consume_subst_step(
    remaining_steps: &mut usize,
    property: &str,
) -> Result<(), ResolveError> {
    if *remaining_steps == 0 {
        return Err(ResolveError::EvalDepthExceeded {
            property: property.chars().take(64).collect(),
        });
    }
    *remaining_steps -= 1;
    Ok(())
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

/// `attr(..., <fallback>)` 拆分出的回退文本与尾部空白标记。
///
/// 产出文本同时剥离前导与尾部 CSS 空白（与 Chrome 158 计算值/替换流一致），
/// 而 `has_trailing_ws_after_token` 独立记录首个非空白记号之后是否存在尾部空白记号，
/// 供自定义属性路径维持 Blink 对 `attr(data-m type(*), var(--empty) )` 的污点语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AttrFallback<'a> {
    pub(crate) text: &'a str,
    pub(crate) has_trailing_ws_after_token: bool,
}

/// 剥离字符串末尾未转义的 CSS Syntax Level 3 空白字符，保留 `foo\ ` 与十六进制转义终止空格。
pub(crate) fn trim_end_css_ws(s: &str) -> &str {
    zenui_css_value_parse::lexer::trim_end_css_ascii_ws(s)
}

pub(crate) fn parse_attr_header<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
) -> Option<(&'a str, AttrKind<'a>, Option<AttrFallback<'a>>)> {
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
            let syntax_tokens = &inner[i + 1..close_idx];
            i = close_idx + 1;
            while i < inner.len() && matches!(inner[i].token, CssToken::Whitespace) {
                i += 1;
            }
            AttrKind::TypeSyntax(syntax_tokens)
        }
        _ => AttrKind::Legacy,
    };
    let fallback_raw = if i < inner.len() {
        if !matches!(inner[i].token, CssToken::Comma) {
            return None;
        }
        // 剥离逗号后的前导空白与闭合括号前的尾部空白（保留 `Delim('\\')` 后的换行边界），
        // 并独立记录首个非空白记号之后是否存在尾部空白记号供污点判定使用。
        let fb_raw_tokens = &inner[i + 1..];
        let fb_trimmed = zenui_css_value_parse::lexer::trim_ws_tokens(fb_raw_tokens);
        let fb = if fb_trimmed.is_empty() {
            AttrFallback {
                text: "",
                has_trailing_ws_after_token: false,
            }
        } else {
            AttrFallback {
                text: zenui_css_value_parse::lexer::slice_trimmed_tokens(src, fb_raw_tokens),
                has_trailing_ws_after_token: fb_raw_tokens
                    .last()
                    .is_some_and(|t| matches!(t.token, CssToken::Whitespace)),
            }
        };
        Some(fb)
    } else {
        None
    };
    Some((attr_name.as_str(), kind, fallback_raw))
}

/// 按 CSS Values 5 记号流规则解析 `attr(name <attr-unit> | number)` 数值：
/// 仅跳过前导 `/*…*/` 注释，紧接首个记号须为有限 `<number-token>`（拒绝前导空白、
/// 带单位维度或百分比），且立即停止消费并忽略其后所有文本（与 Chrome 158 单记号解析一致）。
fn parse_attr_finite_number(attr_val: &str) -> Option<f64> {
    zenui_css_value_parse::lexer::consume_first_attr_number(attr_val)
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

/// `attr(... type(<syntax>))` 原始 HTML 属性值的预算检查、EOF 恢复与语法预检结果。
pub(crate) enum AttrPrepareOutcome {
    /// 恢复并校验通过的 `<declaration-value>` 文本。
    Valid(String),
    /// 含非法顶层 `;`/`!`、错配闭括号或畸形替换记号，应走回退/IACVT。
    Invalid,
    /// NUL 扩展长度、EOF 恢复后字节数或括号嵌套深度超出硬预算上限。
    BudgetExceeded,
}

/// 统一对 `attr(... type(<syntax>))` 的 HTML 原始属性值执行 NUL 扩展预检、
/// CSS Syntax 3 EOF 恢复、恢复后字节预算检查与 `<declaration-value>` 校验。
pub(crate) fn prepare_attr_type_syntax_input(attr_val: &str) -> AttrPrepareOutcome {
    let trimmed = zenui_css_value_parse::lexer::trim_css_ascii_ws(attr_val);
    if sanitized_css_nul_len(trimmed) > MAX_VAR_EXPANDED_BYTES {
        return AttrPrepareOutcome::BudgetExceeded;
    }
    let recovered = zenui_css_value_parse::parser::recover_declaration_value_eof(trimmed);
    if recovered.len() > MAX_VAR_EXPANDED_BYTES {
        return AttrPrepareOutcome::BudgetExceeded;
    }
    let cleaned = zenui_css_value_parse::lexer::trim_css_ascii_ws(&recovered);
    match validate_declaration_value_str(cleaned, false, true) {
        Ok(()) => AttrPrepareOutcome::Valid(cleaned.to_owned()),
        Err(err) if err.message().contains("maximum depth") => AttrPrepareOutcome::BudgetExceeded,
        Err(_) => AttrPrepareOutcome::Invalid,
    }
}

pub(crate) fn parse_allowed_attr_syntax(
    syntax_tokens: &[SpannedToken],
) -> Option<Option<PropertySyntax>> {
    parse_attr_type_syntax_tokens(syntax_tokens)
}

pub(crate) fn finish_attr_type_syntax(
    substituted: &str,
    syntax: Option<&PropertySyntax>,
    full_cascade: bool,
) -> Option<String> {
    let clean = sanitize_css_nul(substituted);
    let trimmed = zenui_css_value_parse::lexer::trim_css_ascii_ws(&clean);
    validate_declaration_value_str(trimmed, false, false).ok()?;
    if is_single_css_wide_keyword(trimmed) {
        // CSS Values 5 `attr(... type(<syntax>))`（含 `type(*)`）在嵌套替换后拒绝 CSS-wide 关键字，
        // 触发回退或 guaranteed-invalid，避免属性值伪造级联回滚指令。
        return None;
    }
    let normalized = zenui_css_value_parse::lexer::normalize_eof_trailing_backslash_escape(trimmed);
    let Some(syntax) = syntax else {
        return Some(normalized.into_owned());
    };
    let parsed = parse_value(&normalized).ok()?;
    matches_public_syntax_runtime(syntax, &parsed, &normalized, full_cascade)
        .then(|| normalized.into_owned())
}

/// 在标准属性 `var()`/`attr()` 替换期求值单个 `attr(...)` 调用：
/// 仅 `type(<syntax>)` / `type(*)` 对属性值执行嵌套 `var()`/`attr()` 替换与环检测。
#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_attr_in_standard_prop<'a>(
    src: &'a str,
    inner: &'a [SpannedToken],
    custom: &CustomResolver<'_>,
    facts: &Facts,
    strict_missing: StrictMissing<'_>,
    for_font_size: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> Result<StandardAttrOutcome<'a>, ResolveError> {
    consume_subst_step(remaining_steps, "attr()")?;
    let Some((attr_name, kind, fallback_meta)) = parse_attr_header(src, inner) else {
        return Ok(StandardAttrOutcome::Invalid);
    };
    let fallback_raw = fallback_meta.map(|fb| fb.text);
    if let Some(fb) = fallback_raw
        && validate_declaration_value_str(fb, false, true).is_err()
    {
        return Ok(StandardAttrOutcome::Invalid);
    }
    let parsed_type_syntax = if let AttrKind::TypeSyntax(syntax_str) = kind {
        let Some(ps) = parse_allowed_attr_syntax(syntax_str) else {
            return Ok(StandardAttrOutcome::Invalid);
        };
        Some(ps)
    } else {
        None
    };
    // CSS Values 5：无论何种 `attr()` 形式或属性是否存在，只要命中当前活跃属性栈即构成循环。
    if active_attrs.iter().any(|a| a == attr_name) {
        return Ok(StandardAttrOutcome::Cycle(attr_name.to_owned()));
    }
    let take_fallback = |fb: Option<&'a str>| match fb {
        Some("") => StandardAttrOutcome::EmptyFallback,
        Some(f) => StandardAttrOutcome::Fallback {
            attr_name,
            fallback: f,
        },
        None => StandardAttrOutcome::Invalid,
    };
    let present = facts.subject().and_then(|n| n.attr(attr_name));
    match kind {
        AttrKind::Legacy => {
            if let Some(attr_val) = present.as_deref() {
                let escaped =
                    try_escape_css_string_literal_bounded(attr_val, MAX_VAR_EXPANDED_BYTES)
                        .ok_or_else(|| ResolveError::EvalDepthExceeded {
                            property: "attr()".to_owned(),
                        })?;
                return Ok(StandardAttrOutcome::Present(escaped));
            }
            Ok(match fallback_raw {
                Some("") => StandardAttrOutcome::EmptyFallback,
                Some(fb) => StandardAttrOutcome::Fallback {
                    attr_name,
                    fallback: fb,
                },
                None => StandardAttrOutcome::EmptyString,
            })
        }
        AttrKind::RawString => {
            if let Some(attr_val) = present.as_deref() {
                let escaped =
                    try_escape_css_string_literal_bounded(attr_val, MAX_VAR_EXPANDED_BYTES)
                        .ok_or_else(|| ResolveError::EvalDepthExceeded {
                            property: "attr()".to_owned(),
                        })?;
                return Ok(StandardAttrOutcome::Present(escaped));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::Number => {
            if let Some(attr_val) = present.as_deref()
                && let Some(converted) = eval_attr_number_value(attr_val)
            {
                return Ok(StandardAttrOutcome::Present(converted));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::Unit(unit) => {
            if let Some(attr_val) = present.as_deref()
                && let Some(converted) = eval_attr_unit_value(attr_val, unit)
            {
                return Ok(StandardAttrOutcome::Present(converted));
            }
            Ok(take_fallback(fallback_raw))
        }
        AttrKind::TypeSyntax(_) => {
            let parsed_syntax = parsed_type_syntax.flatten();
            let Some(attr_val) = present.as_deref() else {
                return Ok(take_fallback(fallback_raw));
            };
            let prepared = match prepare_attr_type_syntax_input(attr_val) {
                AttrPrepareOutcome::Valid(s) => s,
                AttrPrepareOutcome::Invalid => return Ok(take_fallback(fallback_raw)),
                AttrPrepareOutcome::BudgetExceeded => {
                    return Err(ResolveError::EvalDepthExceeded {
                        property: "attr()".to_owned(),
                    });
                }
            };
            let sub_text = if has_real_var_or_attr_token(&prepared) {
                active_attrs.push(attr_name.to_owned());
                let inner_strict = strict_missing.when(fallback_raw.is_none());
                let res = substitute_resolved_vars_with_attrs(
                    &prepared,
                    custom,
                    facts,
                    inner_strict,
                    for_font_size,
                    active_attrs,
                    depth + 1,
                    remaining_steps,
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
                prepared
            };
            match finish_attr_type_syntax(
                &sub_text,
                parsed_syntax.as_ref(),
                custom.is_full_cascade(),
            ) {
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
    Pending(Vec<CustomPropId>),
    Value {
        text: String,
        attr_tainted: bool,
        emitted_literal: bool,
    },
    MissingTheme(String),
    Invalid,
    Cycle(String),
}

fn push_unique_dep(deps: &mut Vec<CustomPropId>, cid: CustomPropId) {
    if !deps.contains(&cid) {
        deps.push(cid);
    }
}

#[allow(clippy::too_many_arguments)]
fn substitute_inside_attr_custom(
    input: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    strict_missing: StrictMissing<'_>,
    from_theme: bool,
    full_cascade: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> Result<CustomInnerSub, ResolveError> {
    if depth > MAX_VAR_DEPTH || input.len() > MAX_VAR_EXPANDED_BYTES {
        return Err(ResolveError::EvalDepthExceeded {
            property: "attr()".to_owned(),
        });
    }
    if !has_real_var_or_attr_token(input) {
        return Ok(CustomInnerSub::Value {
            emitted_literal: !input.trim_ascii().is_empty(),
            text: input.to_owned(),
            attr_tainted: false,
        });
    }
    let Ok(tokens) = tokenize(input) else {
        return Ok(CustomInnerSub::Invalid);
    };
    let mut writer = TokenSafeWriter::with_capacity(input.len());
    let mut prev_end = tokens.first().map_or(0, |t| t.span.offset);
    let mut pending_deps: Vec<CustomPropId> = Vec::new();
    let mut saw_tainted = false;
    let mut emitted_literal = false;
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            consume_subst_step(remaining_steps, "var()")?;
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(if !pending_deps.is_empty() {
                    CustomInnerSub::Pending(pending_deps)
                } else {
                    CustomInnerSub::Invalid
                });
            };
            let inner = &tokens[i + 1..close_idx];
            let Some((var_name, fb)) = split_var_args(input, inner) else {
                return Ok(if !pending_deps.is_empty() {
                    CustomInnerSub::Pending(pending_deps)
                } else {
                    CustomInnerSub::Invalid
                });
            };
            match lookup_var(&var_name) {
                CustomLookup::Pending => {
                    if let Some(cid) = CustomPropId::lookup_existing(&var_name) {
                        push_unique_dep(&mut pending_deps, cid);
                    }
                }
                CustomLookup::Valid {
                    value,
                    attr_tainted,
                } => {
                    saw_tainted |= attr_tainted;
                    if pending_deps.is_empty() {
                        writer.push_substituted(&value);
                    }
                }
                lookup_fail @ (CustomLookup::GuaranteedInvalid | CustomLookup::Missing(_)) => {
                    if let Some(fb_raw) = fb {
                        match substitute_inside_attr_custom(
                            fb_raw,
                            facts,
                            lookup_var,
                            strict_missing.when(pending_deps.is_empty()),
                            from_theme,
                            full_cascade,
                            active_attrs,
                            depth + 1,
                            remaining_steps,
                        )? {
                            CustomInnerSub::Pending(deps) => {
                                for cid in deps {
                                    push_unique_dep(&mut pending_deps, cid);
                                }
                            }
                            CustomInnerSub::Value {
                                text,
                                attr_tainted,
                                emitted_literal: sub_lit,
                            } => {
                                saw_tainted |= attr_tainted;
                                emitted_literal |= sub_lit;
                                if pending_deps.is_empty() {
                                    writer.push_substituted(&text);
                                }
                            }
                            other => {
                                if pending_deps.is_empty() {
                                    return Ok(other);
                                }
                            }
                        }
                    } else if pending_deps.is_empty() {
                        if let CustomLookup::Missing(missing_name) = lookup_fail {
                            if from_theme {
                                return Ok(CustomInnerSub::MissingTheme(missing_name));
                            }
                            if strict_missing.is_strict(&missing_name) {
                                return Err(ResolveError::MissingThemeToken { name: missing_name });
                            }
                            return Ok(CustomInnerSub::Invalid);
                        }
                        return Ok(CustomInnerSub::Invalid);
                    }
                }
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded { property: var_name });
            }
            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            i = close_idx + 1;
            continue;
        }
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("attr")
        {
            let Some(close_idx) = find_matching_paren(&tokens, i) else {
                return Ok(if !pending_deps.is_empty() {
                    CustomInnerSub::Pending(pending_deps)
                } else {
                    CustomInnerSub::Invalid
                });
            };
            let inner = &tokens[i + 1..close_idx];
            match eval_attr_in_custom_step_inner(
                input,
                inner,
                facts,
                lookup_var,
                strict_missing.when(pending_deps.is_empty()),
                from_theme,
                full_cascade,
                active_attrs,
                depth + 1,
                remaining_steps,
            )? {
                CustomInnerAttr::Pending(deps) => {
                    for cid in deps {
                        push_unique_dep(&mut pending_deps, cid);
                    }
                }
                CustomInnerAttr::Resolved {
                    value,
                    attr_tainted,
                } => {
                    saw_tainted |= attr_tainted;
                    if pending_deps.is_empty() {
                        writer.push_substituted(&value);
                    }
                }
                CustomInnerAttr::MissingTheme(m) => {
                    if pending_deps.is_empty() {
                        return Ok(CustomInnerSub::MissingTheme(m));
                    }
                }
                CustomInnerAttr::Invalid => {
                    if pending_deps.is_empty() {
                        return Ok(CustomInnerSub::Invalid);
                    }
                }
                CustomInnerAttr::Cycle(entry) => {
                    if pending_deps.is_empty() {
                        return Ok(CustomInnerSub::Cycle(entry));
                    }
                }
            }
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded {
                    property: "attr()".to_owned(),
                });
            }
            prev_end = tokens[close_idx].span.offset + tokens[close_idx].span.len;
            i = close_idx + 1;
            continue;
        }
        let tok_end = tok.span.offset + tok.span.len;
        if pending_deps.is_empty() {
            emitted_literal = true;
            writer.push_literal_with_gap(
                &tok.token,
                &input[prev_end..tok.span.offset],
                &input[tok.span.offset..tok_end],
            );
            if writer.len() > MAX_VAR_EXPANDED_BYTES {
                return Err(ResolveError::EvalDepthExceeded {
                    property: "attr()".to_owned(),
                });
            }
        }
        prev_end = tok_end;
        i += 1;
    }
    if !pending_deps.is_empty() {
        return Ok(CustomInnerSub::Pending(pending_deps));
    }
    Ok(CustomInnerSub::Value {
        text: writer.into_string(),
        attr_tainted: saw_tainted,
        emitted_literal,
    })
}

enum CustomInnerAttr {
    Pending(Vec<CustomPropId>),
    Resolved { value: String, attr_tainted: bool },
    MissingTheme(String),
    Invalid,
    Cycle(String),
}

#[allow(clippy::too_many_arguments)]
fn eval_custom_attr_fallback(
    attr_name: &str,
    fallback: Option<AttrFallback<'_>>,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    strict_missing: StrictMissing<'_>,
    from_theme: bool,
    full_cascade: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> Result<CustomInnerAttr, ResolveError> {
    let Some(fb) = fallback else {
        return Ok(CustomInnerAttr::Invalid);
    };
    if fb.text.is_empty() {
        return Ok(CustomInnerAttr::Resolved {
            value: String::new(),
            attr_tainted: false,
        });
    }
    // 回退求值期间维持当前属性名在活跃栈上：若回退直接或间接再次引用同一属性名则按循环降为无效，
    // 若命中更外层活跃属性名则继续向外冒泡。
    active_attrs.push(attr_name.to_owned());
    let sub_res = substitute_inside_attr_custom(
        fb.text,
        facts,
        lookup_var,
        strict_missing,
        from_theme,
        full_cascade,
        active_attrs,
        depth + 1,
        remaining_steps,
    );
    active_attrs.pop();
    match sub_res? {
        CustomInnerSub::Pending(deps) => Ok(CustomInnerAttr::Pending(deps)),
        CustomInnerSub::Value {
            text,
            attr_tainted,
            emitted_literal,
        } => {
            let trimmed = trim_end_css_ws(&text);
            Ok(CustomInnerAttr::Resolved {
                // W3C / Chrome 158 规则：产出文本剥离尾部空白；回退若含非空文本、字面记号、
                // 尾部空白记号或继承污点则对自定义属性施加 `attr()` 污点。
                attr_tainted: !trimmed.is_empty()
                    || emitted_literal
                    || attr_tainted
                    || fb.has_trailing_ws_after_token,
                value: trimmed.to_owned(),
            })
        }
        CustomInnerSub::MissingTheme(m) => Ok(CustomInnerAttr::MissingTheme(m)),
        CustomInnerSub::Invalid => Ok(CustomInnerAttr::Invalid),
        CustomInnerSub::Cycle(entry) => {
            if entry == attr_name {
                Ok(CustomInnerAttr::Invalid)
            } else {
                Ok(CustomInnerAttr::Cycle(entry))
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_attr_in_custom_step_inner(
    src: &str,
    inner: &[SpannedToken],
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    strict_missing: StrictMissing<'_>,
    from_theme: bool,
    full_cascade: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> Result<CustomInnerAttr, ResolveError> {
    consume_subst_step(remaining_steps, "attr()")?;
    let Some((attr_name, kind, fallback_raw)) = parse_attr_header(src, inner) else {
        return Ok(CustomInnerAttr::Invalid);
    };
    if let Some(fb) = fallback_raw
        && validate_declaration_value_str(fb.text, false, true).is_err()
    {
        return Ok(CustomInnerAttr::Invalid);
    }
    let parsed_type_syntax = if let AttrKind::TypeSyntax(syntax_str) = kind {
        let Some(ps) = parse_allowed_attr_syntax(syntax_str) else {
            return Ok(CustomInnerAttr::Invalid);
        };
        Some(ps)
    } else {
        None
    };
    if active_attrs.iter().any(|a| a == attr_name) {
        return Ok(CustomInnerAttr::Cycle(attr_name.to_owned()));
    }
    let eval_fb = |active: &mut Vec<String>, steps: &mut usize| {
        eval_custom_attr_fallback(
            attr_name,
            fallback_raw,
            facts,
            lookup_var,
            strict_missing,
            from_theme,
            full_cascade,
            active,
            depth,
            steps,
        )
    };
    let present = facts.subject().and_then(|n| n.attr(attr_name));
    match kind {
        AttrKind::Legacy => {
            if let Some(attr_val) = present.as_deref() {
                let escaped =
                    try_escape_css_string_literal_bounded(attr_val, MAX_VAR_EXPANDED_BYTES)
                        .ok_or_else(|| ResolveError::EvalDepthExceeded {
                            property: "attr()".to_owned(),
                        })?;
                return Ok(CustomInnerAttr::Resolved {
                    value: escaped,
                    attr_tainted: true,
                });
            }
            if fallback_raw.is_none() {
                return Ok(CustomInnerAttr::Resolved {
                    value: "\"\"".to_owned(),
                    attr_tainted: true,
                });
            }
            eval_fb(active_attrs, remaining_steps)
        }
        AttrKind::RawString => {
            if let Some(attr_val) = present.as_deref() {
                let escaped =
                    try_escape_css_string_literal_bounded(attr_val, MAX_VAR_EXPANDED_BYTES)
                        .ok_or_else(|| ResolveError::EvalDepthExceeded {
                            property: "attr()".to_owned(),
                        })?;
                return Ok(CustomInnerAttr::Resolved {
                    value: escaped,
                    attr_tainted: true,
                });
            }
            eval_fb(active_attrs, remaining_steps)
        }
        AttrKind::Number => {
            if let Some(attr_val) = present.as_deref()
                && let Some(converted) = eval_attr_number_value(attr_val)
            {
                return Ok(CustomInnerAttr::Resolved {
                    value: converted,
                    attr_tainted: true,
                });
            }
            eval_fb(active_attrs, remaining_steps)
        }
        AttrKind::Unit(unit) => {
            if let Some(attr_val) = present.as_deref()
                && let Some(converted) = eval_attr_unit_value(attr_val, unit)
            {
                return Ok(CustomInnerAttr::Resolved {
                    value: converted,
                    attr_tainted: true,
                });
            }
            eval_fb(active_attrs, remaining_steps)
        }
        AttrKind::TypeSyntax(_) => {
            let parsed_syntax = parsed_type_syntax.flatten();
            let Some(attr_val) = present.as_deref() else {
                return eval_fb(active_attrs, remaining_steps);
            };
            let prepared = match prepare_attr_type_syntax_input(attr_val) {
                AttrPrepareOutcome::Valid(s) => s,
                AttrPrepareOutcome::Invalid => return eval_fb(active_attrs, remaining_steps),
                AttrPrepareOutcome::BudgetExceeded => {
                    return Err(ResolveError::EvalDepthExceeded {
                        property: "attr()".to_owned(),
                    });
                }
            };
            let sub_text = if has_real_var_or_attr_token(&prepared) {
                active_attrs.push(attr_name.to_owned());
                let inner_strict = strict_missing.when(fallback_raw.is_none());
                let res = substitute_inside_attr_custom(
                    &prepared,
                    facts,
                    lookup_var,
                    inner_strict,
                    from_theme,
                    full_cascade,
                    active_attrs,
                    depth + 1,
                    remaining_steps,
                );
                active_attrs.pop();
                match res? {
                    CustomInnerSub::Pending(deps) => return Ok(CustomInnerAttr::Pending(deps)),
                    CustomInnerSub::Value { text, .. } => text,
                    CustomInnerSub::MissingTheme(m) => {
                        if fallback_raw.is_some() {
                            return eval_fb(active_attrs, remaining_steps);
                        }
                        return Ok(CustomInnerAttr::MissingTheme(m));
                    }
                    CustomInnerSub::Invalid => return eval_fb(active_attrs, remaining_steps),
                    CustomInnerSub::Cycle(entry) => {
                        if entry == attr_name {
                            return eval_fb(active_attrs, remaining_steps);
                        }
                        return Ok(CustomInnerAttr::Cycle(entry));
                    }
                }
            } else {
                prepared
            };
            match finish_attr_type_syntax(&sub_text, parsed_syntax.as_ref(), full_cascade) {
                Some(converted) => Ok(CustomInnerAttr::Resolved {
                    value: converted,
                    attr_tainted: true,
                }),
                None => eval_fb(active_attrs, remaining_steps),
            }
        }
        AttrKind::UnknownUnit => eval_fb(active_attrs, remaining_steps),
    }
}

/// 在自定义属性固定点归约单步中求值顶层 `attr(...)` 调用。
#[allow(clippy::too_many_arguments)]
pub(crate) fn eval_attr_in_custom_step(
    src: &str,
    inner: &[SpannedToken],
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    strict_missing: StrictMissing<'_>,
    from_theme: bool,
    full_cascade: bool,
    steps: usize,
    remaining_steps: &mut usize,
) -> Result<CustomAttrOutcome, ResolveError> {
    let mut active_attrs = Vec::new();
    match eval_attr_in_custom_step_inner(
        src,
        inner,
        facts,
        lookup_var,
        strict_missing,
        from_theme,
        full_cascade,
        &mut active_attrs,
        steps,
        remaining_steps,
    )? {
        CustomInnerAttr::Pending(deps) => Ok(CustomAttrOutcome::Pending(deps)),
        CustomInnerAttr::Resolved {
            value,
            attr_tainted,
        } => Ok(CustomAttrOutcome::Resolved {
            value,
            attr_tainted,
        }),
        CustomInnerAttr::MissingTheme(m) => Ok(CustomAttrOutcome::MissingTheme(m)),
        CustomInnerAttr::Invalid | CustomInnerAttr::Cycle(_) => Ok(CustomAttrOutcome::Invalid),
    }
}

/// 在活跃依赖探测阶段验证 `attr(... type(<syntax>))` 属性值是否能通过内部替换与语法校验，
/// 保证 `font-size` / `line-height` 延迟循环检测与求值器走完全一致的主路径/回退分支判定。
#[allow(clippy::too_many_arguments)]
pub(crate) fn probe_attr_type_syntax_active(
    attr_name: &str,
    trimmed: &str,
    parsed_syntax: Option<&PropertySyntax>,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    full_cascade: bool,
    active_attrs: &mut Vec<String>,
    depth: usize,
    remaining_steps: &mut usize,
) -> AttrActiveProbe {
    if trimmed.len() > MAX_VAR_EXPANDED_BYTES {
        return AttrActiveProbe::Succeeded;
    }
    let sub_text = if has_real_var_or_attr_token(trimmed) {
        active_attrs.push(attr_name.to_owned());
        let res = substitute_inside_attr_custom(
            trimmed,
            facts,
            lookup_var,
            StrictMissing::DISABLED,
            false,
            full_cascade,
            active_attrs,
            depth + 1,
            remaining_steps,
        );
        active_attrs.pop();
        match res {
            Ok(CustomInnerSub::Value { text, .. }) => text,
            Ok(CustomInnerSub::Invalid | CustomInnerSub::MissingTheme(_)) => {
                return AttrActiveProbe::Fallback;
            }
            Ok(CustomInnerSub::Cycle(entry)) => {
                return if entry == attr_name {
                    AttrActiveProbe::Fallback
                } else {
                    AttrActiveProbe::BubbleCycle
                };
            }
            Ok(CustomInnerSub::Pending(_)) | Err(_) => return AttrActiveProbe::Succeeded,
        }
    } else {
        trimmed.to_owned()
    };
    if finish_attr_type_syntax(&sub_text, parsed_syntax, full_cascade).is_some() {
        AttrActiveProbe::Succeeded
    } else {
        AttrActiveProbe::Fallback
    }
}

/// 提取 `raw` 中当前处于活跃求值路径的 `Pending` 自定义属性目标（同时穿透 `var()` 与 `attr(...)` 及其回退），
/// 直接复用与求值器同源的 `eval_attr_in_custom_step_inner`，杜绝依赖收集与求值器分支漂移。
pub(crate) fn extract_active_pending_targets(
    raw: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    full_cascade: bool,
) -> Vec<CustomPropId> {
    let mut out = Vec::new();
    let mut seen: HashSet<CustomPropId> = HashSet::new();
    let mut active_attrs: Vec<String> = Vec::new();
    let mut remaining_steps = MAX_SUBST_STEPS;
    collect_pending_targets(
        raw,
        facts,
        lookup_var,
        full_cascade,
        &mut active_attrs,
        &mut out,
        &mut seen,
        0,
        &mut remaining_steps,
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn collect_pending_targets(
    raw: &str,
    facts: &Facts,
    lookup_var: &impl Fn(&str) -> CustomLookup,
    full_cascade: bool,
    active_attrs: &mut Vec<String>,
    out: &mut Vec<CustomPropId>,
    seen: &mut HashSet<CustomPropId>,
    depth: usize,
    remaining_steps: &mut usize,
) {
    if depth > MAX_VAR_DEPTH || *remaining_steps == 0 || !has_real_var_or_attr_token(raw) {
        return;
    }
    let Ok(tokens) = tokenize(raw) else {
        return;
    };
    let mut i = 0;
    while i < tokens.len() && *remaining_steps > 0 {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("var")
            && let Some(close_idx) = find_matching_paren(&tokens, i)
        {
            *remaining_steps = remaining_steps.saturating_sub(1);
            let inner = &tokens[i + 1..close_idx];
            if let Some((var_name, fb)) = split_var_args(raw, inner) {
                match lookup_var(&var_name) {
                    CustomLookup::Pending => {
                        if let Some(cid) = CustomPropId::lookup_existing(&var_name)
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
                                full_cascade,
                                active_attrs,
                                out,
                                seen,
                                depth + 1,
                                remaining_steps,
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
            if let Ok(CustomInnerAttr::Pending(deps)) = eval_attr_in_custom_step_inner(
                raw,
                inner,
                facts,
                lookup_var,
                StrictMissing::DISABLED,
                false,
                full_cascade,
                active_attrs,
                depth,
                remaining_steps,
            ) {
                for cid in deps {
                    if seen.insert(cid) {
                        out.push(cid);
                    }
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
                if tokens[i..=end_idx].iter().any(|t| {
                    !matches!(t.token, CssToken::Whitespace)
                        && span_overlaps_any(t.span, tainted_spans)
                }) {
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

/// 延迟 `font-size`/`line-height` 预展开路径中追踪包装自定义属性区间的字节范围列表。
pub(crate) type FontDeferSpanList = Vec<(CustomPropId, usize, usize)>;

/// 延迟 `font-size`/`line-height` 预展开路径中递归展开子表达式的回调签名。
type FontDeferExpandFn<'a> = dyn FnMut(&str, &mut Vec<String>, &mut usize, &mut FontDeferSpanList) -> FontDeferSubOutcome
    + 'a;

/// 延迟 `font-size`/`line-height` 预展开路径中单个 `attr(...)` 或其递归子表达式的求值结果。
pub(crate) enum FontDeferSubOutcome {
    Value { text: String, hit_deferred: bool },
    Invalid,
    Cycle(String),
}

/// 在延迟 `font-size`/`line-height` 预展开路径中求值单个 `attr(...)`，
/// 与标准/自定义属性求值器共享全类型循环检测、回退期间属性栈与 `<syntax>` 预校验不变量。
#[allow(clippy::too_many_arguments)]
pub(crate) fn expand_non_deferred_attr_for_font(
    raw: &str,
    inner: &[SpannedToken],
    facts: &Facts,
    depth: usize,
    from_theme: bool,
    full_cascade: bool,
    lookup_var: &dyn Fn(&str) -> CustomLookup,
    active_attrs: &mut Vec<String>,
    remaining_steps: &mut usize,
    spans: &mut FontDeferSpanList,
    expand_sub: &mut FontDeferExpandFn<'_>,
) -> FontDeferSubOutcome {
    if *remaining_steps == 0 {
        return FontDeferSubOutcome::Invalid;
    }
    *remaining_steps -= 1;
    let Some((attr_name, kind, fb_meta)) = parse_attr_header(raw, inner) else {
        return FontDeferSubOutcome::Invalid;
    };
    let fb_raw = fb_meta.map(|f| f.text);
    if let Some(fb) = fb_raw
        && validate_declaration_value_str(fb, false, true).is_err()
    {
        return FontDeferSubOutcome::Invalid;
    }
    let parsed_type_syntax = if let AttrKind::TypeSyntax(s) = kind {
        let Some(ps) = parse_allowed_attr_syntax(s) else {
            return FontDeferSubOutcome::Invalid;
        };
        Some(ps)
    } else {
        None
    };
    if active_attrs.iter().any(|a| a == attr_name) {
        return FontDeferSubOutcome::Cycle(attr_name.to_owned());
    }
    let eval_fallback = |active: &mut Vec<String>,
                         steps: &mut usize,
                         out_spans: &mut FontDeferSpanList,
                         expand_fn: &mut FontDeferExpandFn<'_>| {
        let Some(fb) = fb_raw else {
            return FontDeferSubOutcome::Invalid;
        };
        if fb.is_empty() {
            return FontDeferSubOutcome::Value {
                text: String::new(),
                hit_deferred: false,
            };
        }
        active.push(attr_name.to_owned());
        let res = expand_fn(fb, active, steps, out_spans);
        active.pop();
        match res {
            FontDeferSubOutcome::Value { text, hit_deferred } => FontDeferSubOutcome::Value {
                text: trim_end_css_ws(&text).to_owned(),
                hit_deferred,
            },
            FontDeferSubOutcome::Invalid => FontDeferSubOutcome::Invalid,
            FontDeferSubOutcome::Cycle(entry) => {
                if entry == attr_name {
                    FontDeferSubOutcome::Invalid
                } else {
                    FontDeferSubOutcome::Cycle(entry)
                }
            }
        }
    };
    let present = facts.subject().and_then(|n| n.attr(attr_name));
    match kind {
        AttrKind::Legacy | AttrKind::RawString => {
            if let Some(v) = present.as_deref() {
                return match try_escape_css_string_literal_bounded(v, MAX_VAR_EXPANDED_BYTES) {
                    Some(text) => FontDeferSubOutcome::Value {
                        text,
                        hit_deferred: false,
                    },
                    None => FontDeferSubOutcome::Invalid,
                };
            }
            if matches!(kind, AttrKind::Legacy) && fb_raw.is_none() {
                return FontDeferSubOutcome::Value {
                    text: "\"\"".to_owned(),
                    hit_deferred: false,
                };
            }
            eval_fallback(active_attrs, remaining_steps, spans, expand_sub)
        }
        AttrKind::Number => {
            if let Some(v) = present.as_deref()
                && let Some(text) = eval_attr_number_value(v)
            {
                return FontDeferSubOutcome::Value {
                    text,
                    hit_deferred: false,
                };
            }
            eval_fallback(active_attrs, remaining_steps, spans, expand_sub)
        }
        AttrKind::Unit(u) => {
            if let Some(v) = present.as_deref()
                && let Some(text) = eval_attr_unit_value(v, u)
            {
                return FontDeferSubOutcome::Value {
                    text,
                    hit_deferred: false,
                };
            }
            eval_fallback(active_attrs, remaining_steps, spans, expand_sub)
        }
        AttrKind::TypeSyntax(_) => {
            let parsed_syntax = parsed_type_syntax.flatten();
            let Some(v) = present.as_deref() else {
                return eval_fallback(active_attrs, remaining_steps, spans, expand_sub);
            };
            let prepared = match prepare_attr_type_syntax_input(v) {
                AttrPrepareOutcome::Valid(s) => s,
                AttrPrepareOutcome::Invalid => {
                    return eval_fallback(active_attrs, remaining_steps, spans, expand_sub);
                }
                AttrPrepareOutcome::BudgetExceeded => return FontDeferSubOutcome::Invalid,
            };
            let mut nested_spans = Vec::new();
            active_attrs.push(attr_name.to_owned());
            let expanded = expand_sub(&prepared, active_attrs, remaining_steps, &mut nested_spans);
            active_attrs.pop();
            let (sub, nested_hit_deferred) = match expanded {
                FontDeferSubOutcome::Value { text, hit_deferred } => (text, hit_deferred),
                FontDeferSubOutcome::Invalid => {
                    return eval_fallback(active_attrs, remaining_steps, spans, expand_sub);
                }
                FontDeferSubOutcome::Cycle(entry) => {
                    if entry == attr_name {
                        return eval_fallback(active_attrs, remaining_steps, spans, expand_sub);
                    }
                    return FontDeferSubOutcome::Cycle(entry);
                }
            };
            // 即使子表达式命中延迟 `em`/`lh` 自定义属性，也必须先基于阶段 4 的初算类型值执行
            // `finish_attr_type_syntax` 语法校验：若类型不匹配（如 `type(<color>)` 收到 `<length>`），
            // 立即转走回退分支，避免把未激活的延迟变量泄漏给循环消解器造成误判 IACVT。
            let converted = if nested_hit_deferred {
                active_attrs.push(attr_name.to_owned());
                let concrete = substitute_inside_attr_custom(
                    &sub,
                    facts,
                    &|name| lookup_var(name),
                    StrictMissing::DISABLED,
                    from_theme,
                    full_cascade,
                    active_attrs,
                    depth + 1,
                    remaining_steps,
                );
                active_attrs.pop();
                match concrete {
                    Ok(CustomInnerSub::Value {
                        text: concrete_text,
                        ..
                    }) if finish_attr_type_syntax(
                        &concrete_text,
                        parsed_syntax.as_ref(),
                        full_cascade,
                    )
                    .is_some() =>
                    {
                        Some(
                            zenui_css_value_parse::lexer::normalize_eof_trailing_backslash_escape(
                                &sub,
                            )
                            .into_owned(),
                        )
                    }
                    Ok(CustomInnerSub::Cycle(entry)) if entry != attr_name => {
                        return FontDeferSubOutcome::Cycle(entry);
                    }
                    _ => None,
                }
            } else {
                finish_attr_type_syntax(&sub, parsed_syntax.as_ref(), full_cascade)
            };
            if let Some(text) = converted {
                if nested_hit_deferred {
                    *spans = nested_spans;
                }
                FontDeferSubOutcome::Value {
                    text,
                    hit_deferred: nested_hit_deferred,
                }
            } else {
                eval_fallback(active_attrs, remaining_steps, spans, expand_sub)
            }
        }
        AttrKind::UnknownUnit => eval_fallback(active_attrs, remaining_steps, spans, expand_sub),
    }
}
