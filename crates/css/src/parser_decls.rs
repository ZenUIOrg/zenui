//! CSS 声明列表与 `@property` 描述符块解析器。
//!
//! 将声明切分、括号深度校验、`!important` 规则与 `@property` 描述符容错集中在单一模块，
//! 同时保持 `SelectorProfile::Restricted` 严格报错与 `SelectorProfile::FullCascade`
//! 贴合浏览器的单条声明/描述符丢弃语义。

use crate::at_rule::PropertyRule;
use crate::lexer::{CssToken, DelimKind, ParseError, Span, SpannedToken, tokenize};
use crate::parser::{ParsedDeclaration, trim_ws};
use crate::selector::SelectorProfile;
use crate::value::{
    CssValue, ListSeparator, MAX_VALUE_DEPTH, parse_value_tokens, tokens_contain_var_or_attr,
    validate_declaration_value_tokens,
};

/// 声明列表解析模式（控制 `!important`、`FullCascade` 容错与 `@property initial-value` 的记号流准入）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeclListMode {
    Style,
    StyleFullCascade,
    StyleFullCascadeStrict,
    Keyframes,
    KeyframesFullCascade,
    PropertyRule,
    PropertyRuleFullCascade,
}

impl DeclListMode {
    const fn is_property_rule(self) -> bool {
        matches!(self, Self::PropertyRule | Self::PropertyRuleFullCascade)
    }

    const fn is_tolerant_block(self) -> bool {
        matches!(
            self,
            Self::StyleFullCascade | Self::KeyframesFullCascade | Self::PropertyRuleFullCascade
        )
    }
}

/// 识别必须在所有模式下向上传播的结构性/容量上限解析错误（避免 `FullCascade` 吞掉 DoS 上限或非法嵌套）。
pub(crate) fn is_hard_parse_limit_error(err: &ParseError) -> bool {
    let msg = err.message();
    msg.contains("exceeds maximum")
        || msg.contains("maximum node budget")
        || msg.contains("nested rules are not allowed")
}

/// 识别必须在已定界规则的 prelude / 子解析器中向上传播的容量与预算上限错误。
///
/// 当外层 `take_prelude_and_block` 已完成 `{ … }` / `;` 边界切分后，prelude 内部出现未闭合
/// 括号（如 `@supports (foo [bar) { … }`）在 `FullCascade` 下属于单条规则可恢复的语法错误，
/// 仅 `exceeds maximum` 与 `maximum node budget` 类资源硬上限必须继续向上传播。
pub(crate) fn is_hard_budget_error(err: &ParseError) -> bool {
    let msg = err.message();
    msg.contains("exceeds maximum") || msg.contains("maximum node budget")
}

/// 识别必须在隔离单条目下沉入口中向上传播的资源/深度上限解析错误。
///
/// 隔离下沉入口（单条声明、单个选择器、单条 `@property` 注册）彼此有显式边界，
/// 未闭合注释/字符串/括号只会污染当前候选并由该条目返回丢弃，不能把同批合法候选一并中止；
/// 仅 `exceeds maximum` 类容量与嵌套深度上限继续作为硬错误返回。
#[must_use]
pub fn is_hard_resource_limit_error(err: &ParseError) -> bool {
    err.message().contains("exceeds maximum")
}

/// 按 CSS Properties & Values API Level 1 校验 `@property` `syntax` 描述串是否合法。
///
/// 在 `FullCascade` 下用于判定后续无效 `syntax` 描述符（如 `syntax: "<bogus>"`）应被忽略、
/// 不覆盖同一 `@property` 块内先前有效的 `syntax` 描述符。
pub(crate) fn is_valid_property_syntax_string(raw: &str) -> bool {
    crate::property_syntax::parse_syntax_string(raw, true).is_some()
}

fn apply_property_syntax_value(
    rule: &mut PropertyRule,
    value: &CssValue,
    tolerant: bool,
    offset: usize,
) -> Result<(), ParseError> {
    match value {
        CssValue::String(s) if is_valid_property_syntax_string(s) => {
            rule.syntax = Some(s.clone());
            Ok(())
        }
        _ if tolerant => Ok(()),
        CssValue::String(_) => Err(ParseError::new(
            "invalid `@property` `syntax` descriptor",
            offset,
        )),
        _ => Err(ParseError::new(
            "`@property` `syntax` descriptor must be a string",
            offset,
        )),
    }
}

fn apply_property_inherits_value(
    rule: &mut PropertyRule,
    value: &CssValue,
    tolerant: bool,
    offset: usize,
) -> Result<(), ParseError> {
    match value {
        CssValue::Ident(kw) if kw.eq_ignore_ascii_case("true") => {
            rule.inherits = Some(true);
            Ok(())
        }
        CssValue::Ident(kw) if kw.eq_ignore_ascii_case("false") => {
            rule.inherits = Some(false);
            Ok(())
        }
        _ if tolerant => Ok(()),
        _ => Err(ParseError::new(
            "`@property` `inherits` descriptor must be `true` or `false`",
            offset,
        )),
    }
}

fn finalize_property_rule(rule: PropertyRule, offset: usize) -> Result<PropertyRule, ParseError> {
    if rule.syntax.is_none() || rule.inherits.is_none() {
        return Err(ParseError::new(
            "`@property` requires both `syntax` and `inherits` descriptors",
            offset,
        ));
    }
    // CSS Properties & Values Level 1：非通用语法（`syntax != "*"`）必须提供非空 `initial-value`。
    if let Some(ref syntax) = rule.syntax {
        let trimmed_syntax = syntax.trim_ascii();
        if trimmed_syntax.is_empty() {
            return Err(ParseError::new(
                "`@property` `syntax` descriptor cannot be empty",
                offset,
            ));
        }
        if trimmed_syntax != "*" {
            let missing_or_empty = rule
                .initial_value
                .as_deref()
                .is_none_or(|v| v.trim_ascii().is_empty());
            if missing_or_empty {
                return Err(ParseError::new(
                    "`@property` with non-universal `syntax` requires a non-empty `initial-value`",
                    offset,
                ));
            }
        }
    }
    Ok(rule)
}

pub(crate) fn parse_property_block(
    src: &str,
    name: &str,
    block: &[SpannedToken],
    offset: usize,
    profile: SelectorProfile,
) -> Result<PropertyRule, ParseError> {
    let tolerant = profile == SelectorProfile::FullCascade;
    let decl_mode = if tolerant {
        DeclListMode::PropertyRuleFullCascade
    } else {
        DeclListMode::PropertyRule
    };
    let decls = parse_declaration_list(src, block, decl_mode)?;
    let mut rule = PropertyRule {
        name: name.to_owned(),
        syntax: None,
        inherits: None,
        initial_value: None,
    };
    for decl in decls {
        match decl.property.as_str() {
            "syntax" => apply_property_syntax_value(&mut rule, &decl.value, tolerant, offset)?,
            "inherits" => apply_property_inherits_value(&mut rule, &decl.value, tolerant, offset)?,
            "initial-value" => rule.initial_value = Some(decl.raw_value),
            _ if tolerant => {}
            other => {
                return Err(ParseError::new(
                    format!("unknown `@property` descriptor `{other}`"),
                    offset,
                ));
            }
        }
    }
    finalize_property_rule(rule, offset)
}

/// 判断词法切片是否以可承载任意 `<declaration-value>`（含顶层 `{ ... }`）的声明头部开头：
/// 自定义属性 `--ident :` 或 `@property` 规则内的 `initial-value :`。
pub(crate) fn is_raw_decl_start(tokens: &[SpannedToken], mode: DeclListMode) -> bool {
    let mut iter = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace));
    let Some(SpannedToken {
        token: CssToken::Ident(name),
        ..
    }) = iter.next()
    else {
        return false;
    };
    let allows_raw = (name.starts_with("--") && name.len() > 2)
        || (mode.is_property_rule() && name.eq_ignore_ascii_case("initial-value"));
    if !allows_raw {
        return false;
    }
    matches!(
        iter.next(),
        Some(SpannedToken {
            token: CssToken::Colon,
            ..
        })
    )
}

fn is_at_rule_start(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .find(|t| !matches!(t.token, CssToken::Whitespace))
        .is_some_and(|t| matches!(t.token, CssToken::AtKeyword(_)))
}

pub(crate) fn parse_declaration_list(
    src: &str,
    tokens: &[SpannedToken],
    mode: DeclListMode,
) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut stmt_is_raw = is_raw_decl_start(tokens, mode);
    let mut stmt_is_at_rule = is_at_rule_start(tokens);
    let mut stmt_malformed = false;
    let mut stack: Vec<(DelimKind, usize)> = Vec::new();
    for idx in 0..=tokens.len() {
        let is_end = idx == tokens.len();
        let is_semi =
            !is_end && stack.is_empty() && matches!(tokens[idx].token, CssToken::Semicolon);
        if !is_end && !is_semi {
            match tokens[idx].token {
                CssToken::Url(_) => {
                    if stack.len() >= MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS declaration nesting exceeds maximum depth",
                            tokens[idx].span.offset,
                        ));
                    }
                }
                CssToken::LeftParen | CssToken::Function(_) => {
                    if stack.len() >= MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS declaration nesting exceeds maximum depth",
                            tokens[idx].span.offset,
                        ));
                    }
                    stack.push((DelimKind::Paren, tokens[idx].span.offset));
                }
                CssToken::LeftBracket => {
                    if stack.len() >= MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS declaration nesting exceeds maximum depth",
                            tokens[idx].span.offset,
                        ));
                    }
                    stack.push((DelimKind::Bracket, tokens[idx].span.offset));
                }
                CssToken::LeftBrace => {
                    // 自定义属性、`@property initial-value` 与函数/括号内部（如 `var(--x, {color:red;})`）
                    // 允许配对 `{ ... }` 块；`FullCascade` 容错块（样式/内联/`@property`/`@keyframes`）按
                    // CSS Syntax 3 吞掉含顶层 `{ ... }` 的畸形语句并继续恢复其余声明；
                    // 仅受限块在顶层出现 `{` 时按非法嵌套规则拒绝。
                    if stmt_is_raw || !stack.is_empty() || mode.is_tolerant_block() {
                        if stack.len() >= MAX_VALUE_DEPTH {
                            return Err(ParseError::new(
                                "CSS declaration nesting exceeds maximum depth",
                                tokens[idx].span.offset,
                            ));
                        }
                        if !stmt_is_raw && stack.is_empty() {
                            stmt_malformed = true;
                        }
                        stack.push((DelimKind::Brace, tokens[idx].span.offset));
                    } else {
                        return Err(ParseError::new(
                            "nested rules are not allowed inside a declaration block",
                            tokens[idx].span.offset,
                        ));
                    }
                }
                CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                    let (expected, ch) = match tokens[idx].token {
                        CssToken::RightParen => (DelimKind::Paren, ')'),
                        CssToken::RightBracket => (DelimKind::Bracket, ']'),
                        CssToken::RightBrace => (DelimKind::Brace, '}'),
                        _ => unreachable!(),
                    };
                    if stack.last().map(|(k, _)| *k) == Some(expected) {
                        stack.pop();
                        // CSS Syntax 3：容错声明列表遇到顶层 `@keyword ... { ... }` 块时，
                        // 配对外层 `}` 即结束该无效 at-rule 语句，确保紧随其后的合法声明正常恢复；
                        // 非 `@` 语句仍继续吞至 `;` 或 EOF。
                        if mode.is_tolerant_block()
                            && stmt_is_at_rule
                            && expected == DelimKind::Brace
                            && stack.is_empty()
                        {
                            start = idx + 1;
                            stmt_malformed = false;
                            let rest = tokens.get(start..).unwrap_or(&[]);
                            stmt_is_raw = is_raw_decl_start(rest, mode);
                            stmt_is_at_rule = is_at_rule_start(rest);
                        }
                    } else if mode.is_tolerant_block() {
                        // `FullCascade` 容错块按浏览器单声明容错语义丢弃含孤立闭括号的当前声明，
                        // 不中止同一块内其余合法声明或描述符。
                        stmt_malformed = true;
                    } else {
                        return Err(ParseError::new(
                            format!("unexpected `{ch}` in declaration value"),
                            tokens[idx].span.offset,
                        ));
                    }
                }
                _ => {}
            }
            continue;
        }
        let was_malformed = stmt_malformed;
        stmt_malformed = false;
        let raw_slice = &tokens[start..idx];
        start = idx + 1;
        let rest = tokens.get(start..).unwrap_or(&[]);
        stmt_is_raw = is_raw_decl_start(rest, mode);
        stmt_is_at_rule = is_at_rule_start(rest);
        if !stack.is_empty() {
            if !mode.is_tolerant_block() {
                let open_offset = stack.last().expect("non-empty stack").1;
                return Err(ParseError::new(
                    "unterminated delimiter in declaration value",
                    open_offset,
                ));
            }
            if was_malformed {
                stack.clear();
                continue;
            }
            let Some(first_non_ws) = raw_slice
                .iter()
                .position(|t| !matches!(t.token, CssToken::Whitespace))
            else {
                stack.clear();
                continue;
            };
            // CSS Syntax Level 3：容错声明列表在 EOF 遇到未闭合 `(`/`[`/`{` 时自动按逆序补齐闭合分隔符，
            // 使先前合法声明全部存活且尾部 `calc(`/`var(` 表达式可按浏览器规则完成解析。
            let eof_offset = raw_slice
                .last()
                .map_or(src.len(), |t| t.span.offset + t.span.len);
            let mut closed_tokens =
                Vec::with_capacity(raw_slice.len() - first_non_ws + stack.len());
            closed_tokens.extend_from_slice(&raw_slice[first_non_ws..]);
            let mut closer_suffix = String::with_capacity(stack.len());
            for (kind, _) in stack.drain(..).rev() {
                let (tok, ch) = match kind {
                    DelimKind::Paren => (CssToken::RightParen, ')'),
                    DelimKind::Bracket => (CssToken::RightBracket, ']'),
                    DelimKind::Brace => (CssToken::RightBrace, '}'),
                };
                closed_tokens.push(SpannedToken {
                    token: tok,
                    span: Span::new(eof_offset, 0),
                });
                closer_suffix.push(ch);
            }
            match parse_single_declaration(src, &closed_tokens, mode, Some(&closer_suffix)) {
                Ok(decl) => out.push(decl),
                Err(err) if !is_hard_parse_limit_error(&err) => {}
                Err(err) => return Err(err),
            }
            continue;
        }
        if was_malformed {
            continue;
        }
        let Some(first_non_ws) = raw_slice
            .iter()
            .position(|t| !matches!(t.token, CssToken::Whitespace))
        else {
            continue;
        };
        // 空白或纯注释自定义属性声明（如 `--x: ;`、`--x: /*c*/;`）统一在 `parse_single_declaration` 内归一为空值 `""`。
        match parse_single_declaration(src, &raw_slice[first_non_ws..], mode, None) {
            Ok(decl) => out.push(decl),
            Err(err) if mode.is_tolerant_block() && !is_hard_parse_limit_error(&err) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(out)
}

fn parse_single_declaration(
    src: &str,
    tokens: &[SpannedToken],
    mode: DeclListMode,
    eof_closer_suffix: Option<&str>,
) -> Result<ParsedDeclaration, ParseError> {
    let allow_important = matches!(
        mode,
        DeclListMode::Style | DeclListMode::StyleFullCascade | DeclListMode::StyleFullCascadeStrict
    );
    let Some(SpannedToken {
        token: CssToken::Ident(prop),
        span: prop_span,
    }) = tokens.first()
    else {
        return Err(ParseError::new(
            "expected property name at start of declaration",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    };
    let property = if prop.starts_with("--") {
        if prop.len() == 2 {
            return Err(ParseError::new(
                "custom property name must contain at least one character after `--`",
                prop_span.offset,
            ));
        }
        prop.clone()
    } else {
        prop.to_ascii_lowercase()
    };
    let allow_raw_value =
        property.starts_with("--") || (mode.is_property_rule() && property == "initial-value");
    let after_prop = &tokens[1..];
    let Some(colon_rel) = after_prop
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
    else {
        return Err(ParseError::new(
            format!("expected `:` after property `{property}`"),
            prop_span.offset,
        ));
    };
    if !matches!(after_prop[colon_rel].token, CssToken::Colon) {
        return Err(ParseError::new(
            format!("expected `:` after property `{property}`"),
            prop_span.offset,
        ));
    }
    let raw_after_colon = &after_prop[colon_rel + 1..];
    let mut value_tokens = trim_ws(raw_after_colon);
    let mut important = false;
    if value_tokens.len() >= 2 {
        let len = value_tokens.len();
        if let CssToken::Ident(kw) = &value_tokens[len - 1].token
            && kw.eq_ignore_ascii_case("important")
        {
            // `!` 与 `important` 之间允许空白。
            let mut bang_idx = len - 2;
            while bang_idx > 0 && matches!(value_tokens[bang_idx].token, CssToken::Whitespace) {
                bang_idx -= 1;
            }
            if matches!(value_tokens[bang_idx].token, CssToken::Delim('!')) {
                if !allow_important {
                    return Err(ParseError::new(
                        "`!important` is not allowed in `@property` or `@keyframes`",
                        value_tokens[bang_idx].span.offset,
                    ));
                }
                important = true;
                value_tokens = trim_ws(&value_tokens[..bang_idx]);
            }
        }
    }
    // CSS Syntax Level 3 `<declaration-value>` 禁止任意深度的 `bad-string`/`bad-url` 与尾部 `!important` 之外的顶层 `!`。
    let mut bang_stack: Vec<DelimKind> = Vec::new();
    for tok in value_tokens {
        match tok.token {
            CssToken::BadString => {
                return Err(ParseError::new(
                    "invalid CSS string token in declaration value",
                    tok.span.offset,
                ));
            }
            CssToken::BadUrl => {
                return Err(ParseError::new(
                    "invalid CSS `url()` token in declaration value",
                    tok.span.offset,
                ));
            }
            CssToken::LeftParen | CssToken::Function(_) => bang_stack.push(DelimKind::Paren),
            CssToken::LeftBracket => bang_stack.push(DelimKind::Bracket),
            CssToken::LeftBrace => bang_stack.push(DelimKind::Brace),
            CssToken::RightParen if bang_stack.last() == Some(&DelimKind::Paren) => {
                bang_stack.pop();
            }
            CssToken::RightBracket if bang_stack.last() == Some(&DelimKind::Bracket) => {
                bang_stack.pop();
            }
            CssToken::RightBrace if bang_stack.last() == Some(&DelimKind::Brace) => {
                bang_stack.pop();
            }
            CssToken::Delim('!') if bang_stack.is_empty() => {
                return Err(ParseError::new(
                    "unexpected top-level `!` in declaration value",
                    tok.span.offset,
                ));
            }
            _ => {}
        }
    }
    if value_tokens.is_empty() && !allow_raw_value {
        return Err(ParseError::new(
            format!("missing value for property `{property}`"),
            prop_span.offset,
        ));
    }
    // 空白或纯注释自定义属性声明（`--x: ;`、`--x: /*c*/;`、`--x: !important`）均归一为空值 `""`；
    // 若容错词法器在 EOF 自动收口了未闭合字符串、`url(` 或定界符，补齐对应闭合符以保持下游可重解析。
    let raw_value = assemble_eof_recovered_value(src, value_tokens, eof_closer_suffix);
    let is_property_initial_value = mode.is_property_rule() && property == "initial-value";
    if is_property_initial_value {
        // CSS Properties & Values Level 1：在 `FullCascade` 下，语法完好的 `var()`/`attr()`
        // 仍属合法 `<declaration-value>` 描述符，必须写入并覆盖先前的 `initial-value` 以便整条
        // `@property` 在规则级校验中失效；畸形 `var()`/`attr()` 则在描述符级被静默丢弃。
        // 受限档保持解析期直接拒绝替换函数。
        let allow_subst = mode == DeclListMode::PropertyRuleFullCascade;
        validate_declaration_value_tokens(value_tokens, 0, allow_subst)?;
    } else if allow_raw_value {
        // 自定义属性始终按 `<declaration-value>` 递归校验嵌套 `var()` 与 `attr()` 语法。
        validate_declaration_value_tokens(value_tokens, 0, true)?;
    }
    let has_full_cascade_subst = matches!(
        mode,
        DeclListMode::StyleFullCascade
            | DeclListMode::StyleFullCascadeStrict
            | DeclListMode::KeyframesFullCascade
    ) && tokens_contain_var_or_attr(value_tokens);
    let mut value = match parse_value_tokens(value_tokens) {
        Ok(v) => v,
        Err(_) if allow_raw_value => {
            CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens))
        }
        Err(_) if has_full_cascade_subst => {
            // CSS Variables 1 / Values 5：含合法 `var()`/`attr()` 的标准属性在解析期保留原始记号流，
            // 推迟至替换完成后再执行完整属性语法校验。
            validate_declaration_value_tokens(value_tokens, 0, true)?;
            CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens))
        }
        Err(err) => return Err(err),
    };
    if !allow_raw_value
        && matches!(
            &value,
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } if items.iter().any(|item| matches!(item, CssValue::Empty))
        )
    {
        if has_full_cascade_subst {
            validate_declaration_value_tokens(value_tokens, 0, true)?;
            value = CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens));
        } else {
            return Err(ParseError::new(
                format!("empty comma-separated item in `{property}` value"),
                prop_span.offset,
            ));
        }
    }
    Ok(ParsedDeclaration {
        property,
        raw_value,
        value,
        important,
    })
}

fn assemble_eof_recovered_value(
    src: &str,
    value_tokens: &[SpannedToken],
    eof_closer_suffix: Option<&str>,
) -> String {
    if let Some(suffix) = eof_closer_suffix {
        let orig_len = value_tokens.len().saturating_sub(suffix.len());
        let orig_tokens = &value_tokens[..orig_len];
        if has_eof_unclosed_trailing_leaf(src, orig_tokens) {
            crate::at_rule::render_tokens_raw(value_tokens)
        } else {
            let trimmed = trim_ws(orig_tokens);
            let mut s = crate::lexer::normalize_token_slice(src, trimmed);
            // 防御性兜底：若 `orig_tokens` 末尾恰好为裸 `Delim('\\')`（无紧随换行空白），
            // 补一枚 `\n` 防止直接拼接合成闭合定界符 `suffix` 时把 `)` / `]` / `}` 误转义。
            if matches!(
                trimmed.last().map(|t| &t.token),
                Some(CssToken::Delim('\\'))
            ) {
                s.push('\n');
            }
            s.push_str(suffix);
            s
        }
    } else if has_eof_unclosed_trailing_leaf(src, value_tokens) {
        crate::at_rule::render_tokens_raw(value_tokens)
    } else {
        slice_source(src, value_tokens)
    }
}

/// 按 CSS Syntax Level 3 EOF 恢复规则补齐孤立声明值中的未闭合字符串、未引号 `url(`、
/// 注释与定界符（`(` / `[` / `{`），并统一将 NUL (`\0`) 与尾部悬空反斜杠转义归一为 `U+FFFD`。
///
/// 若输入包含顶层 `;` / `!`、未配对闭合定界符、`bad-string`/`bad-url` 或嵌套深度超出
/// `MAX_VALUE_DEPTH`，则保留原样（仅做 NUL 替换），交由下游解析器按规范拒绝为无效值。
pub(crate) fn recover_declaration_value_eof(raw: &str) -> String {
    let sanitized: std::borrow::Cow<'_, str> = if raw.contains('\0') {
        std::borrow::Cow::Owned(raw.replace('\0', "\u{FFFD}"))
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    let src = sanitized.as_ref();
    let (mut tokens, eof_unclosed) = crate::lexer::tokenize_tolerant_checked(src);
    let mut stack: Vec<DelimKind> = Vec::new();
    for tok in &tokens {
        match tok.token {
            CssToken::BadString | CssToken::BadUrl => return src.to_owned(),
            CssToken::Url(_) if stack.len() >= MAX_VALUE_DEPTH => return src.to_owned(),
            CssToken::Semicolon | CssToken::Delim('!') if stack.is_empty() => {
                return src.to_owned();
            }
            CssToken::LeftParen | CssToken::Function(_) => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return src.to_owned();
                }
                stack.push(DelimKind::Paren);
            }
            CssToken::LeftBracket => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return src.to_owned();
                }
                stack.push(DelimKind::Bracket);
            }
            CssToken::LeftBrace => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return src.to_owned();
                }
                stack.push(DelimKind::Brace);
            }
            CssToken::RightParen if stack.pop() != Some(DelimKind::Paren) => {
                return src.to_owned();
            }
            CssToken::RightBracket if stack.pop() != Some(DelimKind::Bracket) => {
                return src.to_owned();
            }
            CssToken::RightBrace if stack.pop() != Some(DelimKind::Brace) => {
                return src.to_owned();
            }
            _ => {}
        }
    }
    if stack.is_empty() && !eof_unclosed {
        return crate::lexer::normalize_eof_trailing_backslash_escape(src).into_owned();
    }
    let eof_closer_suffix = if stack.is_empty() {
        None
    } else {
        let mut suffix = String::with_capacity(stack.len());
        let eof_offset = src.len();
        for kind in stack.into_iter().rev() {
            let (tok, ch) = match kind {
                DelimKind::Paren => (CssToken::RightParen, ')'),
                DelimKind::Bracket => (CssToken::RightBracket, ']'),
                DelimKind::Brace => (CssToken::RightBrace, '}'),
            };
            tokens.push(SpannedToken {
                token: tok,
                span: Span::new(eof_offset, 0),
            });
            suffix.push(ch);
        }
        Some(suffix)
    };
    assemble_eof_recovered_value(src, &tokens, eof_closer_suffix.as_deref())
}

fn has_eof_unclosed_trailing_leaf(src: &str, tokens: &[SpannedToken]) -> bool {
    let Some(last) = tokens.last() else {
        return false;
    };
    let slice = src
        .get(last.span.offset..last.span.offset + last.span.len)
        .unwrap_or("");
    let ends_with_unescaped = |s: &str, ch: char| -> bool {
        s.ends_with(ch)
            && s[..s.len() - ch.len_utf8()]
                .bytes()
                .rev()
                .take_while(|&b| b == b'\\')
                .count()
                % 2
                == 0
    };
    match &last.token {
        CssToken::String(_) => {
            let Some(quote) = slice.chars().next() else {
                return true;
            };
            slice.len() < 2 || !ends_with_unescaped(slice, quote)
        }
        CssToken::Url(_) => !ends_with_unescaped(slice, ')'),
        _ => false,
    }
}

pub(crate) fn slice_source(src: &str, tokens: &[SpannedToken]) -> String {
    crate::lexer::normalize_token_slice(src, trim_ws(tokens))
}

pub(crate) fn slice_source_ref<'a>(src: &'a str, tokens: &[SpannedToken]) -> &'a str {
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return "";
    };
    let start = first.span.offset;
    let end = last.span.offset + last.span.len;
    src.get(start..end).unwrap_or("")
}

/// 校验独立下沉声明值的结构平衡性：拒绝顶层 `;`、未配对分隔符以及标准属性顶层 `{`，
/// 防止注释隐藏花括号或分号逃逸出单条声明边界；嵌套深度超限时返回硬解析错误。
fn validate_isolated_value_tokens(
    tokens: &[SpannedToken],
    allow_top_level_brace: bool,
) -> Result<bool, ParseError> {
    let mut stack: Vec<DelimKind> = Vec::new();
    for tok in tokens {
        match tok.token {
            CssToken::Url(_) => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        "CSS declaration nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
            }
            CssToken::LeftParen | CssToken::Function(_) => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        "CSS declaration nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
                stack.push(DelimKind::Paren);
            }
            CssToken::LeftBracket => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        "CSS declaration nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
                stack.push(DelimKind::Bracket);
            }
            CssToken::LeftBrace => {
                if !allow_top_level_brace && stack.is_empty() {
                    return Ok(false);
                }
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        "CSS declaration nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
                stack.push(DelimKind::Brace);
            }
            CssToken::RightParen => {
                if stack.pop() != Some(DelimKind::Paren) {
                    return Ok(false);
                }
            }
            CssToken::RightBracket => {
                if stack.pop() != Some(DelimKind::Bracket) {
                    return Ok(false);
                }
            }
            CssToken::RightBrace => {
                if stack.pop() != Some(DelimKind::Brace) {
                    return Ok(false);
                }
            }
            CssToken::Semicolon if stack.is_empty() => return Ok(false),
            _ => {}
        }
    }
    Ok(stack.is_empty())
}

fn has_top_level_bang(tokens: &[SpannedToken]) -> bool {
    let mut stack: Vec<DelimKind> = Vec::new();
    for tok in tokens {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(DelimKind::Paren),
            CssToken::LeftBracket => stack.push(DelimKind::Bracket),
            CssToken::LeftBrace => stack.push(DelimKind::Brace),
            CssToken::RightParen if stack.last() == Some(&DelimKind::Paren) => {
                stack.pop();
            }
            CssToken::RightBracket if stack.last() == Some(&DelimKind::Bracket) => {
                stack.pop();
            }
            CssToken::RightBrace if stack.last() == Some(&DelimKind::Brace) => {
                stack.pop();
            }
            CssToken::Delim('!') if stack.is_empty() => return true,
            _ => {}
        }
    }
    false
}

fn parse_single_ident(raw: &str) -> Result<Option<String>, ParseError> {
    let tokens = match tokenize(raw) {
        Ok(t) => t,
        Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
        Err(_) => return Ok(None),
    };
    let trimmed = trim_ws(&tokens);
    let [
        SpannedToken {
            token: CssToken::Ident(ident),
            ..
        },
    ] = trimmed
    else {
        return Ok(None);
    };
    Ok(Some(ident.clone()))
}

/// 在严格单声明边界内按 `FullCascade` 语义解析一条结构化下沉声明 `(property, value, force_important)`。
///
/// 与把属性名和值拼回完整 CSS 规则文本再重解析不同，本入口将属性名与属性值隔离词法化：
/// 注释隐藏的 `}` / `{` 或顶层 `;` 只能使当前声明返回 `Ok(None)`，不可能逃逸注入全局规则、
/// `@property` 或中断同批其他候选；硬上限错误仍返回 `Err`。
pub(crate) fn parse_single_lowered_declaration(
    property: &str,
    value: &str,
    force_important: bool,
) -> Result<Option<ParsedDeclaration>, ParseError> {
    let Some(raw_prop) = parse_single_ident(property)? else {
        return Ok(None);
    };
    if raw_prop == "--" {
        return Ok(None);
    }
    let is_custom = raw_prop.starts_with("--");
    let prop_name = if is_custom {
        raw_prop
    } else {
        raw_prop.to_ascii_lowercase()
    };
    let val_tokens = match tokenize(value) {
        Ok(t) => t,
        Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
        Err(_) => return Ok(None),
    };
    if !validate_isolated_value_tokens(&val_tokens, is_custom)? {
        return Ok(None);
    }
    let mut value_tokens = trim_ws(&val_tokens);
    let mut parsed_important = false;
    if value_tokens.len() >= 2 {
        let len = value_tokens.len();
        if let CssToken::Ident(kw) = &value_tokens[len - 1].token
            && kw.eq_ignore_ascii_case("important")
        {
            let mut bang_idx = len - 2;
            while bang_idx > 0 && matches!(value_tokens[bang_idx].token, CssToken::Whitespace) {
                bang_idx -= 1;
            }
            if matches!(value_tokens[bang_idx].token, CssToken::Delim('!')) {
                parsed_important = true;
                value_tokens = trim_ws(&value_tokens[..bang_idx]);
            }
        }
    }
    if parsed_important && force_important {
        return Ok(None);
    }
    let important = parsed_important || force_important;
    if has_top_level_bang(value_tokens) {
        return Ok(None);
    }
    if value_tokens.is_empty() && !is_custom {
        return Ok(None);
    }
    let raw_value = slice_source(value, value_tokens);
    if is_custom {
        match validate_declaration_value_tokens(value_tokens, 0, true) {
            Ok(()) => {}
            Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
            Err(_) => return Ok(None),
        }
    }
    let has_full_cascade_subst = tokens_contain_var_or_attr(value_tokens);
    let mut parsed_value = match parse_value_tokens(value_tokens) {
        Ok(v) => v,
        Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
        Err(_) if is_custom => CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens)),
        Err(_) if has_full_cascade_subst => {
            match validate_declaration_value_tokens(value_tokens, 0, true) {
                Ok(()) => CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens)),
                Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
                Err(_) => return Ok(None),
            }
        }
        Err(_) => return Ok(None),
    };
    if !is_custom
        && matches!(
            &parsed_value,
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } if items.iter().any(|item| matches!(item, CssValue::Empty))
        )
    {
        if has_full_cascade_subst {
            match validate_declaration_value_tokens(value_tokens, 0, true) {
                Ok(()) => {
                    parsed_value =
                        CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens));
                }
                Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
                Err(_) => return Ok(None),
            }
        } else {
            return Ok(None);
        }
    }
    Ok(Some(ParsedDeclaration {
        property: prop_name,
        raw_value,
        value: parsed_value,
        important,
    }))
}

/// 按 `FullCascade` 描述符容错语义解析结构化下沉的 `@property` 注册，避免字符串拼接重解析导致的块逃逸。
pub(crate) fn parse_property_descriptors_full_cascade(
    name: &str,
    descriptors: &[(String, String)],
) -> Result<Option<PropertyRule>, ParseError> {
    let Some(prop_name) = parse_single_ident(name)? else {
        return Ok(None);
    };
    if !prop_name.starts_with("--") || prop_name.len() <= 2 {
        return Ok(None);
    }
    let mut rule = PropertyRule {
        name: prop_name,
        syntax: None,
        inherits: None,
        initial_value: None,
    };
    for (desc_prop, desc_val) in descriptors {
        let Some(raw_dp) = parse_single_ident(desc_prop)? else {
            continue;
        };
        let dp = raw_dp.to_ascii_lowercase();
        let val_tokens = match tokenize(desc_val) {
            Ok(t) => t,
            Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
            Err(_) => continue,
        };
        if !validate_isolated_value_tokens(&val_tokens, dp == "initial-value")? {
            continue;
        }
        let trimmed = trim_ws(&val_tokens);
        if has_top_level_bang(trimmed) {
            continue;
        }
        match dp.as_str() {
            "syntax" => match parse_value_tokens(trimmed) {
                Ok(val) => apply_property_syntax_value(&mut rule, &val, true, 0)?,
                Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
                Err(_) => {}
            },
            "inherits" => match parse_value_tokens(trimmed) {
                Ok(val) => apply_property_inherits_value(&mut rule, &val, true, 0)?,
                Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
                Err(_) => {}
            },
            "initial-value" => match validate_declaration_value_tokens(trimmed, 0, true) {
                Ok(()) => rule.initial_value = Some(slice_source(desc_val, trimmed)),
                Err(err) if is_hard_resource_limit_error(&err) => return Err(err),
                Err(_) => {}
            },
            _ => {}
        }
    }
    Ok(finalize_property_rule(rule, 0).ok())
}

/// 在严格单声明边界内按 `Restricted` 语义解析一条结构化下沉声明，任何畸形输入均返回显式 `Err`。
pub(crate) fn parse_single_lowered_declaration_strict(
    property: &str,
    value: &str,
    force_important: bool,
) -> Result<ParsedDeclaration, ParseError> {
    let prop_tokens = tokenize(property)?;
    let trimmed_prop = trim_ws(&prop_tokens);
    let [
        SpannedToken {
            token: CssToken::Ident(raw_prop),
            span: prop_span,
        },
    ] = trimmed_prop
    else {
        return Err(ParseError::new(
            format!("invalid CSS property name `{property}`"),
            0,
        ));
    };
    if raw_prop == "--" {
        return Err(ParseError::new(
            "custom property name must contain at least one character after `--`",
            prop_span.offset,
        ));
    }
    let is_custom = raw_prop.starts_with("--");
    let prop_name = if is_custom {
        raw_prop.clone()
    } else {
        raw_prop.to_ascii_lowercase()
    };
    let val_tokens = tokenize(value)?;
    if !validate_isolated_value_tokens(&val_tokens, is_custom)? {
        return Err(ParseError::new(
            format!("malformed or unbalanced declaration value for `{prop_name}`"),
            0,
        ));
    }
    let mut value_tokens = trim_ws(&val_tokens);
    let mut parsed_important = false;
    if value_tokens.len() >= 2 {
        let len = value_tokens.len();
        if let CssToken::Ident(kw) = &value_tokens[len - 1].token
            && kw.eq_ignore_ascii_case("important")
        {
            let mut bang_idx = len - 2;
            while bang_idx > 0 && matches!(value_tokens[bang_idx].token, CssToken::Whitespace) {
                bang_idx -= 1;
            }
            if matches!(value_tokens[bang_idx].token, CssToken::Delim('!')) {
                parsed_important = true;
                value_tokens = trim_ws(&value_tokens[..bang_idx]);
            }
        }
    }
    if parsed_important && force_important {
        return Err(ParseError::new(
            format!("duplicate `!important` in `{prop_name}` declaration"),
            0,
        ));
    }
    let important = parsed_important || force_important;
    if has_top_level_bang(value_tokens) {
        return Err(ParseError::new(
            format!("unexpected top-level `!` in `{prop_name}` declaration"),
            0,
        ));
    }
    if value_tokens.is_empty() && !is_custom {
        return Err(ParseError::new(
            format!("missing value for property `{prop_name}`"),
            0,
        ));
    }
    let raw_value = slice_source(value, value_tokens);
    if is_custom {
        validate_declaration_value_tokens(value_tokens, 0, true)?;
    }
    let parsed_value = match parse_value_tokens(value_tokens) {
        Ok(v) => v,
        Err(_) if is_custom => CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens)),
        Err(err) => return Err(err),
    };
    if !is_custom
        && matches!(
            &parsed_value,
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } if items.iter().any(|item| matches!(item, CssValue::Empty))
        )
    {
        return Err(ParseError::new(
            format!("empty comma-separated item in `{prop_name}` value"),
            0,
        ));
    }
    Ok(ParsedDeclaration {
        property: prop_name,
        raw_value,
        value: parsed_value,
        important,
    })
}

/// 按 `Restricted` 严格语义解析结构化下沉的 `@property` 注册，任何无效名/描述符/缺失项均返回 `Err`。
pub(crate) fn parse_property_descriptors_strict(
    name: &str,
    descriptors: &[(String, String)],
) -> Result<PropertyRule, ParseError> {
    let name_tokens = tokenize(name)?;
    let trimmed_name = trim_ws(&name_tokens);
    let [
        SpannedToken {
            token: CssToken::Ident(prop_name),
            ..
        },
    ] = trimmed_name
    else {
        return Err(ParseError::new(
            format!("invalid `@property` name `{name}`"),
            0,
        ));
    };
    if !prop_name.starts_with("--") || prop_name.len() <= 2 {
        return Err(ParseError::new(
            "`@property` name must be a valid custom property (`--*`)",
            0,
        ));
    }
    let mut rule = PropertyRule {
        name: prop_name.clone(),
        syntax: None,
        inherits: None,
        initial_value: None,
    };
    for (desc_prop, desc_val) in descriptors {
        let dp_tokens = tokenize(desc_prop)?;
        let [
            SpannedToken {
                token: CssToken::Ident(raw_dp),
                ..
            },
        ] = trim_ws(&dp_tokens)
        else {
            return Err(ParseError::new(
                format!("invalid `@property` descriptor name `{desc_prop}`"),
                0,
            ));
        };
        let dp = raw_dp.to_ascii_lowercase();
        let val_tokens = tokenize(desc_val)?;
        if !validate_isolated_value_tokens(&val_tokens, dp == "initial-value")? {
            return Err(ParseError::new(
                format!("malformed `@property` `{dp}` descriptor value"),
                0,
            ));
        }
        let trimmed = trim_ws(&val_tokens);
        if has_top_level_bang(trimmed) {
            return Err(ParseError::new(
                "`!important` is not allowed in `@property`",
                0,
            ));
        }
        match dp.as_str() {
            "syntax" => {
                let val = parse_value_tokens(trimmed)?;
                apply_property_syntax_value(&mut rule, &val, false, 0)?;
            }
            "inherits" => {
                let val = parse_value_tokens(trimmed)?;
                apply_property_inherits_value(&mut rule, &val, false, 0)?;
            }
            "initial-value" => {
                validate_declaration_value_tokens(trimmed, 0, false)?;
                rule.initial_value = Some(slice_source(desc_val, trimmed));
            }
            _ => {
                return Err(ParseError::new(
                    format!("unknown `@property` descriptor `{dp}`"),
                    0,
                ));
            }
        }
    }
    finalize_property_rule(rule, 0)
}

/// `Restricted` 样式规则体拆分出的有序项：常规声明块或嵌套 `@starting-style { … }` 块。
pub(crate) enum RestrictedStyleItem<'a> {
    Decls {
        offset: usize,
        decls: Vec<ParsedDeclaration>,
    },
    StartingStyle {
        at_offset: usize,
        block: &'a [SpannedToken],
    },
}

/// 将 `Restricted` 样式规则体按源码出现顺序拆分为交错的常规声明列表与嵌套 `@starting-style` 子块。
///
/// 其余任何嵌套块仍按 `Restricted` 语义严格返回 `ParseError`，并保持与 CSS Nesting 1 一致的级联次序。
pub(crate) fn split_restricted_style_block<'a>(
    src: &'a str,
    block: &'a [SpannedToken],
) -> Result<Vec<RestrictedStyleItem<'a>>, ParseError> {
    let mut items = Vec::new();
    let mut own_tokens: Vec<SpannedToken> = Vec::new();
    let flush = |own: &mut Vec<SpannedToken>,
                 out: &mut Vec<RestrictedStyleItem<'a>>|
     -> Result<(), ParseError> {
        if own.is_empty() {
            return Ok(());
        }
        let offset = own[0].span.offset;
        let decls = parse_declaration_list(src, own, DeclListMode::Style)?;
        own.clear();
        if !decls.is_empty() {
            out.push(RestrictedStyleItem::Decls { offset, decls });
        }
        Ok(())
    };
    let mut pos = 0;
    while pos < block.len() {
        crate::parser::skip_ws_and_semis(block, &mut pos);
        if pos >= block.len() {
            break;
        }
        if let CssToken::AtKeyword(name) = &block[pos].token
            && name.eq_ignore_ascii_case("starting-style")
        {
            let at_offset = block[pos].span.offset;
            pos += 1;
            let (pt, _prelude, at_block) = crate::parser::take_prelude_and_block(
                src,
                block,
                &mut pos,
                at_offset,
                false,
                crate::parser::PreludeMode::AtRule,
            )?;
            let Some(at_block) = at_block else {
                return Err(ParseError::new(
                    "`@starting-style` must have a `{ … }` block",
                    at_offset,
                ));
            };
            if !trim_ws(pt).is_empty() {
                return Err(ParseError::new(
                    "`@starting-style` does not take a prelude",
                    at_offset,
                ));
            }
            flush(&mut own_tokens, &mut items)?;
            items.push(RestrictedStyleItem::StartingStyle {
                at_offset,
                block: at_block,
            });
            continue;
        }
        let item_start = pos;
        let is_custom = is_raw_decl_start(&block[item_start..], DeclListMode::Style);
        let mut delim_stack: Vec<DelimKind> = Vec::new();
        while pos < block.len() {
            if matches!(block[pos].token, CssToken::Semicolon) && delim_stack.is_empty() {
                pos += 1;
                break;
            }
            if matches!(block[pos].token, CssToken::LeftBrace)
                && delim_stack.is_empty()
                && !is_custom
            {
                return Err(ParseError::new(
                    "nested rules are not allowed inside a declaration block",
                    block[pos].span.offset,
                ));
            }
            match &block[pos].token {
                CssToken::LeftParen | CssToken::Function(_) => delim_stack.push(DelimKind::Paren),
                CssToken::RightParen if delim_stack.last() == Some(&DelimKind::Paren) => {
                    delim_stack.pop();
                }
                CssToken::LeftBracket => delim_stack.push(DelimKind::Bracket),
                CssToken::RightBracket if delim_stack.last() == Some(&DelimKind::Bracket) => {
                    delim_stack.pop();
                }
                CssToken::LeftBrace => delim_stack.push(DelimKind::Brace),
                CssToken::RightBrace if delim_stack.last() == Some(&DelimKind::Brace) => {
                    delim_stack.pop();
                }
                _ => {}
            }
            pos += 1;
        }
        own_tokens.extend_from_slice(&block[item_start..pos]);
    }
    flush(&mut own_tokens, &mut items)?;
    Ok(items)
}
