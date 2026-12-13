//! CSS 声明列表与 `@property` 描述符块解析器。
//!
//! 将声明切分、括号深度校验、`!important` 规则与 `@property` 描述符容错集中在单一模块，
//! 同时保持 `SelectorProfile::Restricted` 严格报错与 `SelectorProfile::FullCascade`
//! 贴合浏览器的单条声明/描述符丢弃语义。

use crate::at_rule::PropertyRule;
use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken, tokenize};
use crate::parser::{ParsedDeclaration, trim_ws};
use crate::selector::SelectorProfile;
use crate::value::{
    CssValue, ListSeparator, MAX_VALUE_DEPTH, is_recoverable_subst_error, parse_value_tokens,
    tokens_contain_var_or_attr, validate_declaration_value_tokens,
};

/// 声明列表解析模式（控制 `!important`、`FullCascade` 容错与 `@property initial-value` 的记号流准入）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeclListMode {
    Style,
    StyleFullCascade,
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
            Self::KeyframesFullCascade | Self::PropertyRuleFullCascade
        )
    }
}

/// 识别必须在所有模式下向上传播的结构性/容量上限解析错误（避免 `FullCascade` 吞掉 DoS 上限或未闭合块）。
pub(crate) fn is_hard_parse_limit_error(err: &ParseError) -> bool {
    let msg = err.message();
    msg.contains("exceeds maximum")
        || msg.contains("unterminated")
        || msg.contains("nested rules are not allowed")
}

/// 按 CSS Properties & Values API Level 1 校验 `@property` `syntax` 描述串是否合法。
///
/// 在 `FullCascade` 下用于判定后续无效 `syntax` 描述符（如 `syntax: "<bogus>"`）应被忽略、
/// 不覆盖同一 `@property` 块内先前有效的 `syntax` 描述符。
pub(crate) fn is_valid_property_syntax_string(raw: &str) -> bool {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == "*" {
        return true;
    }
    let mut count = 0usize;
    for segment in trimmed.split('|') {
        let comp = segment.trim_ascii();
        if comp.is_empty() {
            return false;
        }
        let (base, has_multiplier) = if let Some(rest) = comp.strip_suffix('+') {
            (rest, true)
        } else if let Some(rest) = comp.strip_suffix('#') {
            (rest, true)
        } else {
            (comp, false)
        };
        if base.is_empty() || base != base.trim_ascii() {
            return false;
        }
        if base.starts_with('<') && base.ends_with('>') {
            match base {
                "<length>"
                | "<number>"
                | "<percentage>"
                | "<length-percentage>"
                | "<color>"
                | "<image>"
                | "<url>"
                | "<integer>"
                | "<angle>"
                | "<time>"
                | "<resolution>"
                | "<transform-function>"
                | "<string>"
                | "<custom-ident>" => {}
                "<transform-list>" if !has_multiplier => {}
                _ => return false,
            }
        } else {
            let Ok(tokens) = tokenize(base) else {
                return false;
            };
            let [tok] = tokens.as_slice() else {
                return false;
            };
            let CssToken::Ident(ident) = &tok.token else {
                return false;
            };
            if matches!(
                ident.to_ascii_lowercase().as_str(),
                "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
            ) {
                return false;
            }
        }
        count += 1;
    }
    count > 0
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
            "syntax" => match &decl.value {
                CssValue::String(s) => {
                    if !tolerant || is_valid_property_syntax_string(s) {
                        rule.syntax = Some(s.clone());
                    }
                }
                _ if tolerant => {}
                _ => {
                    return Err(ParseError::new(
                        "`@property` `syntax` descriptor must be a string",
                        offset,
                    ));
                }
            },
            "inherits" => match decl.value {
                CssValue::Ident(ref kw) if kw.eq_ignore_ascii_case("true") => {
                    rule.inherits = Some(true);
                }
                CssValue::Ident(ref kw) if kw.eq_ignore_ascii_case("false") => {
                    rule.inherits = Some(false);
                }
                _ if tolerant => {}
                _ => {
                    return Err(ParseError::new(
                        "`@property` `inherits` descriptor must be `true` or `false`",
                        offset,
                    ));
                }
            },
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

pub(crate) fn parse_declaration_list(
    src: &str,
    tokens: &[SpannedToken],
    mode: DeclListMode,
) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut stmt_is_raw = is_raw_decl_start(tokens, mode);
    let mut stack: Vec<(DelimKind, usize)> = Vec::new();
    for idx in 0..=tokens.len() {
        let is_end = idx == tokens.len();
        let is_semi =
            !is_end && stack.is_empty() && matches!(tokens[idx].token, CssToken::Semicolon);
        if !is_end && !is_semi {
            match tokens[idx].token {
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
                    // 允许配对 `{ ... }` 块；仅当标准属性在顶层出现 `{` 时按非法嵌套规则拒绝。
                    if stmt_is_raw || !stack.is_empty() {
                        if stack.len() >= MAX_VALUE_DEPTH {
                            return Err(ParseError::new(
                                "CSS declaration nesting exceeds maximum depth",
                                tokens[idx].span.offset,
                            ));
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
                    if stack.pop().map(|(k, _)| k) != Some(expected) {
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
        if let Some((_, open_offset)) = stack.last() {
            return Err(ParseError::new(
                "unterminated delimiter in declaration value",
                *open_offset,
            ));
        }
        let raw_slice = &tokens[start..idx];
        start = idx + 1;
        stmt_is_raw = is_raw_decl_start(tokens.get(start..).unwrap_or(&[]), mode);
        let Some(first_non_ws) = raw_slice
            .iter()
            .position(|t| !matches!(t.token, CssToken::Whitespace))
        else {
            continue;
        };
        // 保留尾部空白供自定义属性区分 `--x:;`（空）与 `--x: ;`（单空格记号）。
        match parse_single_declaration(src, &raw_slice[first_non_ws..], mode) {
            Ok(decl) => out.push(decl),
            Err(err)
                if mode == DeclListMode::StyleFullCascade && is_recoverable_subst_error(&err) => {}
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
) -> Result<ParsedDeclaration, ParseError> {
    let allow_important = matches!(mode, DeclListMode::Style | DeclListMode::StyleFullCascade);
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
    // CSS Syntax Level 3 `<declaration-value>` 禁止在尾部 `!important` 之外出现顶层 `!`。
    let mut bang_depth = 0usize;
    for tok in value_tokens {
        match tok.token {
            CssToken::LeftParen
            | CssToken::Function(_)
            | CssToken::LeftBracket
            | CssToken::LeftBrace => bang_depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                bang_depth = bang_depth.saturating_sub(1);
            }
            CssToken::Delim('!') if bang_depth == 0 => {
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
    // 自定义属性中 `--x: ;`（含空白且未携带 `!important`）是合法单空格记号，
    // 与完全空的 `--x:;` 及剥离 `!important` 后为空的 `--x: !important` 区分。
    let raw_value = if property.starts_with("--")
        && !important
        && value_tokens.is_empty()
        && raw_after_colon
            .first()
            .is_some_and(|t| matches!(t.token, CssToken::Whitespace))
    {
        " ".to_owned()
    } else {
        slice_source(src, value_tokens)
    };
    let is_property_initial_value = mode.is_property_rule() && property == "initial-value";
    if is_property_initial_value {
        // CSS Properties & Values Level 1：`@property` 的 `initial-value` 必须计算独立，禁止包含 `var()`/`attr()`，
        // 同时允许合法任意 `<declaration-value>` 记号流。
        validate_declaration_value_tokens(value_tokens, 0, false)?;
    } else if allow_raw_value {
        // 自定义属性始终按 `<declaration-value>` 递归校验嵌套 `var()` 与 `attr()` 语法。
        validate_declaration_value_tokens(value_tokens, 0, true)?;
    }
    let has_full_cascade_subst = matches!(
        mode,
        DeclListMode::StyleFullCascade | DeclListMode::KeyframesFullCascade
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

pub(crate) fn slice_source(src: &str, tokens: &[SpannedToken]) -> String {
    let slice = slice_source_ref(src, tokens).trim_ascii();
    if slice.contains('\0') {
        slice.replace('\0', "\u{FFFD}")
    } else {
        slice.to_owned()
    }
}

pub(crate) fn slice_source_ref<'a>(src: &'a str, tokens: &[SpannedToken]) -> &'a str {
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return "";
    };
    let start = first.span.offset;
    let end = last.span.offset + last.span.len;
    src.get(start..end).unwrap_or("")
}
