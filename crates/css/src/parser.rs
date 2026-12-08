//! 统一 CSS 样式表与 inline `style` 文本解析器。
//!
//! `style="…"` 文本、`css!` 块（经 [`crate::lexer::tokens_to_css`] 还原）与
//! Tailwind 语料中的 CSS 文本都由本模块解析为同一套 [`ParsedDeclaration`] /
//! [`ParsedRule`] / [`ParsedSheet`]，确保整个系统只有一个 CSS 解析器。

use crate::at_rule::{
    ContainerQuery, KeyframeStop, KeyframesRule, MediaQueryList, PropertyRule, SupportsCondition,
    parse_container_query, parse_media_query_list, parse_supports_condition,
};
use crate::lexer::{CssToken, ParseError, SpannedToken, tokenize, tokens_to_css};
use crate::selector::{SelectorList, SelectorProfile, parse_selector_list};
use crate::syntax::Token as SyntaxToken;
use crate::value::{CssValue, parse_value_tokens};

/// 附着在样式规则上的外层条件（`@media`、`@container`、`@supports`、`@starting-style`）。
#[derive(Clone, Debug, PartialEq)]
pub enum RuleCondition {
    /// `@media …`
    Media(MediaQueryList),
    /// `@container …`
    Container(ContainerQuery),
    /// `@supports …`
    Supports(SupportsCondition),
    /// `@starting-style`
    StartingStyle,
}

/// 一条已解析的 CSS 声明。
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedDeclaration {
    /// 属性名（自定义属性保留原大小写；标准属性保持规范小写）。
    pub property: String,
    /// 去掉 `!important` 后的原始值文本（供诊断、语料与自定义属性回读）。
    pub raw_value: String,
    /// 符号保留的结构化值。
    pub value: CssValue,
    /// 是否携带 `!important`。
    pub important: bool,
}

/// 样式表中的一条顶层或展开后的规则。
#[derive(Clone, Debug, PartialEq)]
pub enum ParsedRule {
    /// 样式规则：选择器 + 声明列表 + 生效所需外层条件。
    Style {
        /// 选择器列表。
        selector: SelectorList,
        /// 声明列表，按源码顺序。
        declarations: Vec<ParsedDeclaration>,
        /// 包围本规则的条件链（由外到内）。
        conditions: Vec<RuleCondition>,
    },
    /// `@keyframes` 关键帧定义。
    Keyframes(KeyframesRule),
    /// `@property` 自定义属性登记。
    Property(PropertyRule),
}

/// 解析完成的一张样式表。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedSheet {
    /// 全部规则，按源码顺序。
    pub rules: Vec<ParsedRule>,
    /// 样式规则选择器声明的 class hook（按首次出现去重）。
    pub hooks: Vec<String>,
}

/// 解析 inline `style="…"` 声明列表。
///
/// # Errors
///
/// 声明缺少 `:`、属性名非法、值语法错误或出现非法块结构时返回 [`ParseError`]。
pub fn parse_inline_style(input: &str) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let tokens = tokenize(input)?;
    parse_declaration_list(input, &tokens, true)
}

/// 解析 CSS 样式表文本。
///
/// `profile` 为 [`SelectorProfile::Restricted`] 时仅接受 ZenUI 生产子集的六种
/// at-rule 与受限选择器；[`SelectorProfile::FullCascade`] 额外展开 `@layer` 块
/// 与嵌套样式规则（供 Tailwind 4.3.5 语料解析）。
///
/// # Errors
///
/// 遇到语法错误、未闭合块或不被当前 `profile` 接受的选择器/at-rule 时返回 [`ParseError`]。
pub fn parse_stylesheet(input: &str, profile: SelectorProfile) -> Result<ParsedSheet, ParseError> {
    let tokens = tokenize(input)?;
    let mut sheet = ParsedSheet::default();
    let mut pos = 0;
    parse_rule_list(input, &tokens, &mut pos, profile, &[], &mut sheet)?;
    Ok(sheet)
}

/// 直接解析 `css!` 宏收集到的 [`crate::syntax::Token`] 序列。
///
/// # Errors
///
/// 同 [`parse_stylesheet`]。
pub fn parse_css_tokens(
    tokens: &[SyntaxToken],
    profile: SelectorProfile,
) -> Result<ParsedSheet, ParseError> {
    let text = tokens_to_css(tokens);
    parse_stylesheet(&text, profile)
}

fn parse_rule_list(
    src: &str,
    tokens: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    conditions: &[RuleCondition],
    sheet: &mut ParsedSheet,
) -> Result<(), ParseError> {
    while *pos < tokens.len() {
        skip_ws_and_semis(tokens, pos);
        if *pos >= tokens.len() {
            break;
        }
        if let CssToken::AtKeyword(name) = &tokens[*pos].token {
            let at_offset = tokens[*pos].span.offset;
            let lower = name.to_ascii_lowercase();
            *pos += 1;
            let (prelude, block) = take_prelude_and_block(src, tokens, pos, at_offset)?;
            match lower.as_str() {
                "media" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@media` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let mq = parse_media_query_list(prelude.trim(), profile)?;
                    let mut next = conditions.to_vec();
                    next.push(RuleCondition::Media(mq));
                    let mut sub_pos = 0;
                    parse_rule_list(src, block, &mut sub_pos, profile, &next, sheet)?;
                }
                "container" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@container` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let cq = parse_container_query(prelude.trim(), profile)?;
                    let mut next = conditions.to_vec();
                    next.push(RuleCondition::Container(cq));
                    let mut sub_pos = 0;
                    parse_rule_list(src, block, &mut sub_pos, profile, &next, sheet)?;
                }
                "supports" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@supports` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let sup = parse_supports_condition(prelude.trim(), profile)?;
                    let mut next = conditions.to_vec();
                    next.push(RuleCondition::Supports(sup));
                    let mut sub_pos = 0;
                    parse_rule_list(src, block, &mut sub_pos, profile, &next, sheet)?;
                }
                "starting-style" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@starting-style` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    if !prelude.trim().is_empty() {
                        return Err(ParseError::new(
                            "`@starting-style` does not take a prelude",
                            at_offset,
                        ));
                    }
                    let mut next = conditions.to_vec();
                    next.push(RuleCondition::StartingStyle);
                    let mut sub_pos = 0;
                    parse_rule_list(src, block, &mut sub_pos, profile, &next, sheet)?;
                }
                "keyframes" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@keyframes` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let kf_name = prelude.trim();
                    if kf_name.is_empty() {
                        return Err(ParseError::new("`@keyframes` requires a name", at_offset));
                    }
                    let kf = parse_keyframes_block(src, kf_name, block, at_offset)?;
                    sheet.rules.push(ParsedRule::Keyframes(kf));
                }
                "property" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@property` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let prop_name = prelude.trim();
                    if !prop_name.starts_with("--") || prop_name.len() < 3 {
                        return Err(ParseError::new(
                            format!("`@property` name `{prop_name}` must start with `--`"),
                            at_offset,
                        ));
                    }
                    let rule = parse_property_block(src, prop_name, block, at_offset)?;
                    sheet.rules.push(ParsedRule::Property(rule));
                }
                "layer" if profile == SelectorProfile::FullCascade => {
                    if let Some(block) = block {
                        let mut sub_pos = 0;
                        parse_rule_list(src, block, &mut sub_pos, profile, conditions, sheet)?;
                    }
                }
                other => {
                    return Err(ParseError::new(
                        format!("unsupported at-rule `@{other}`"),
                        at_offset,
                    )
                    .with_suggestion(
                        "supported at-rules are `@media`, `@container`, `@supports`, \
                         `@starting-style`, `@keyframes`, and `@property`",
                    ));
                }
            }
            continue;
        }

        let rule_start = tokens[*pos].span.offset;
        let (selector_text, block) = take_prelude_and_block(src, tokens, pos, rule_start)?;
        let Some(block) = block else {
            return Err(ParseError::new(
                "expected `{ … }` declaration block after selector",
                rule_start,
            ));
        };
        let selector = parse_selector_list(selector_text.trim(), profile)?;
        selector.collect_class_hooks(&mut sheet.hooks);
        if profile == SelectorProfile::FullCascade {
            parse_style_block_with_nesting(src, block, selector, conditions, sheet)?;
        } else {
            let declarations = parse_declaration_list(src, block, true)?;
            sheet.rules.push(ParsedRule::Style {
                selector,
                declarations,
                conditions: conditions.to_vec(),
            });
        }
    }
    Ok(())
}

/// 在 `FullCascade` 下解析可能含嵌套 at-rule / 嵌套选择器的样式规则体（如 Tailwind 生成输出）。
fn parse_style_block_with_nesting(
    src: &str,
    block: &[SpannedToken],
    selector: SelectorList,
    conditions: &[RuleCondition],
    sheet: &mut ParsedSheet,
) -> Result<(), ParseError> {
    let mut own_decl_tokens = Vec::new();
    let mut nested_rules: Vec<ParsedRule> = Vec::new();
    let mut pos = 0;
    while pos < block.len() {
        skip_ws_and_semis(block, &mut pos);
        if pos >= block.len() {
            break;
        }
        // 嵌套条件 at-rule（如 `.bg-red-500\/50 { @supports (...) { background-color: ...; } }`）：
        // 继承外层选择器并叠加条件。
        if let CssToken::AtKeyword(name) = &block[pos].token {
            let at_offset = block[pos].span.offset;
            let lower = name.to_ascii_lowercase();
            pos += 1;
            let (prelude, at_block) = take_prelude_and_block(src, block, &mut pos, at_offset)?;
            if let Some(at_block) = at_block {
                let cond = match lower.as_str() {
                    "media" => Some(RuleCondition::Media(parse_media_query_list(
                        prelude.trim(),
                        SelectorProfile::FullCascade,
                    )?)),
                    "container" => Some(RuleCondition::Container(parse_container_query(
                        prelude.trim(),
                        SelectorProfile::FullCascade,
                    )?)),
                    "supports" => Some(RuleCondition::Supports(parse_supports_condition(
                        prelude.trim(),
                        SelectorProfile::FullCascade,
                    )?)),
                    "starting-style" => Some(RuleCondition::StartingStyle),
                    _ => None,
                };
                if let Some(cond) = cond {
                    let mut next = conditions.to_vec();
                    next.push(cond);
                    let mut sub_sheet = ParsedSheet::default();
                    parse_style_block_with_nesting(
                        src,
                        at_block,
                        selector.clone(),
                        &next,
                        &mut sub_sheet,
                    )?;
                    nested_rules.extend(sub_sheet.rules);
                }
            }
            continue;
        }
        let item_start = pos;
        let mut depth = 0usize;
        let mut saw_brace = false;
        while pos < block.len() {
            match block[pos].token {
                CssToken::LeftParen | CssToken::Function(_) | CssToken::LeftBracket => depth += 1,
                CssToken::RightParen | CssToken::RightBracket => depth = depth.saturating_sub(1),
                CssToken::LeftBrace if depth == 0 => {
                    saw_brace = true;
                    break;
                }
                CssToken::Semicolon if depth == 0 => {
                    pos += 1;
                    break;
                }
                _ => {}
            }
            pos += 1;
        }
        if saw_brace {
            let mut nested_pos = item_start;
            let (nested_sel_text, nested_block) =
                take_prelude_and_block(src, block, &mut nested_pos, block[item_start].span.offset)?;
            pos = nested_pos;
            if let Some(nested_block) = nested_block {
                let nested_sel =
                    parse_selector_list(nested_sel_text.trim(), SelectorProfile::FullCascade)?;
                let mut sub_sheet = ParsedSheet::default();
                parse_style_block_with_nesting(
                    src,
                    nested_block,
                    nested_sel,
                    conditions,
                    &mut sub_sheet,
                )?;
                nested_rules.extend(sub_sheet.rules);
            }
        } else {
            own_decl_tokens.extend_from_slice(&block[item_start..pos]);
        }
    }
    let declarations = parse_declaration_list(src, &own_decl_tokens, true)?;
    if !declarations.is_empty() || nested_rules.is_empty() {
        sheet.rules.push(ParsedRule::Style {
            selector,
            declarations,
            conditions: conditions.to_vec(),
        });
    }
    sheet.rules.extend(nested_rules);
    Ok(())
}

fn parse_property_block(
    src: &str,
    name: &str,
    block: &[SpannedToken],
    offset: usize,
) -> Result<PropertyRule, ParseError> {
    let decls = parse_declaration_list(src, block, false)?;
    let mut rule = PropertyRule {
        name: name.to_owned(),
        syntax: None,
        inherits: None,
        initial_value: None,
    };
    for decl in decls {
        match decl.property.as_str() {
            "syntax" => match decl.value {
                CssValue::String(s) => rule.syntax = Some(s),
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
                _ => {
                    return Err(ParseError::new(
                        "`@property` `inherits` descriptor must be `true` or `false`",
                        offset,
                    ));
                }
            },
            "initial-value" => rule.initial_value = Some(decl.raw_value),
            other => {
                return Err(ParseError::new(
                    format!("unknown `@property` descriptor `{other}`"),
                    offset,
                ));
            }
        }
    }
    Ok(rule)
}

fn parse_keyframes_block(
    src: &str,
    name: &str,
    block: &[SpannedToken],
    at_offset: usize,
) -> Result<KeyframesRule, ParseError> {
    let mut stops = Vec::new();
    let mut pos = 0;
    while pos < block.len() {
        skip_ws_and_semis(block, &mut pos);
        if pos >= block.len() {
            break;
        }
        let stop_offset = block[pos].span.offset;
        let (sel_text, stop_block) = take_prelude_and_block(src, block, &mut pos, stop_offset)?;
        let Some(stop_block) = stop_block else {
            return Err(ParseError::new(
                "expected `{ … }` block after keyframe stop selector",
                stop_offset,
            ));
        };
        let mut offsets = Vec::new();
        for part in sel_text.split(',') {
            let part = part.trim();
            if part.eq_ignore_ascii_case("from") {
                offsets.push(0.0);
            } else if part.eq_ignore_ascii_case("to") {
                offsets.push(100.0);
            } else if let Some(num) = part.strip_suffix('%') {
                let pct: f64 = num.trim().parse().map_err(|_| {
                    ParseError::new(format!("invalid keyframe stop `{part}`"), stop_offset)
                })?;
                offsets.push(pct);
            } else {
                return Err(ParseError::new(
                    format!("invalid keyframe stop `{part}`"),
                    stop_offset,
                ));
            }
        }
        if offsets.is_empty() {
            return Err(ParseError::new("empty keyframe stop", at_offset));
        }
        // ADR-0074：`@keyframes` 内声明不标 `!important`。
        let decls = parse_declaration_list(src, stop_block, false)?;
        let declarations = decls
            .into_iter()
            .map(|d| (d.property, d.raw_value, d.value))
            .collect();
        stops.push(KeyframeStop {
            offsets,
            declarations,
        });
    }
    Ok(KeyframesRule {
        name: name.to_owned(),
        stops,
    })
}

fn parse_declaration_list(
    src: &str,
    tokens: &[SpannedToken],
    allow_important: bool,
) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    for idx in 0..=tokens.len() {
        let is_end = idx == tokens.len();
        let is_semi = !is_end && depth == 0 && matches!(tokens[idx].token, CssToken::Semicolon);
        if !is_end && !is_semi {
            match tokens[idx].token {
                CssToken::LeftParen | CssToken::Function(_) | CssToken::LeftBracket => depth += 1,
                CssToken::RightParen | CssToken::RightBracket => depth = depth.saturating_sub(1),
                CssToken::LeftBrace if depth == 0 => {
                    return Err(ParseError::new(
                        "nested rules are not allowed inside a declaration block",
                        tokens[idx].span.offset,
                    ));
                }
                _ => {}
            }
            continue;
        }
        let slice = trim_ws(&tokens[start..idx]);
        start = idx + 1;
        if slice.is_empty() {
            continue;
        }
        out.push(parse_single_declaration(src, slice, allow_important)?);
    }
    Ok(out)
}

fn parse_single_declaration(
    src: &str,
    tokens: &[SpannedToken],
    allow_important: bool,
) -> Result<ParsedDeclaration, ParseError> {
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
        prop.clone()
    } else {
        prop.to_ascii_lowercase()
    };
    let rest = trim_ws(&tokens[1..]);
    if !matches!(rest.first().map(|t| &t.token), Some(CssToken::Colon)) {
        return Err(ParseError::new(
            format!("expected `:` after property `{property}`"),
            prop_span.offset,
        ));
    }
    let mut value_tokens = trim_ws(&rest[1..]);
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
    let raw_value = slice_source(src, value_tokens);
    let value = parse_value_tokens(value_tokens)?;
    Ok(ParsedDeclaration {
        property,
        raw_value,
        value,
        important,
    })
}

fn take_prelude_and_block<'a>(
    src: &'a str,
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    start_offset: usize,
) -> Result<(&'a str, Option<&'a [SpannedToken]>), ParseError> {
    let prelude_start = *pos;
    let mut depth = 0usize;
    while *pos < tokens.len() {
        match tokens[*pos].token {
            CssToken::LeftParen | CssToken::Function(_) | CssToken::LeftBracket => depth += 1,
            CssToken::RightParen | CssToken::RightBracket => depth = depth.saturating_sub(1),
            CssToken::Semicolon if depth == 0 => {
                let prelude = slice_source_ref(src, &tokens[prelude_start..*pos]);
                *pos += 1;
                return Ok((prelude, None));
            }
            CssToken::LeftBrace if depth == 0 => {
                let prelude = slice_source_ref(src, &tokens[prelude_start..*pos]);
                let brace_offset = tokens[*pos].span.offset;
                *pos += 1;
                let body_start = *pos;
                let mut brace_depth = 1usize;
                while *pos < tokens.len() {
                    match tokens[*pos].token {
                        CssToken::LeftBrace => brace_depth += 1,
                        CssToken::RightBrace => {
                            brace_depth -= 1;
                            if brace_depth == 0 {
                                let block = &tokens[body_start..*pos];
                                *pos += 1;
                                return Ok((prelude, Some(block)));
                            }
                        }
                        _ => {}
                    }
                    *pos += 1;
                }
                return Err(ParseError::new("unterminated `{` block", brace_offset));
            }
            _ => {}
        }
        *pos += 1;
    }
    Err(ParseError::new(
        "unexpected end of CSS input before `{` or `;`",
        start_offset,
    ))
}

fn slice_source(src: &str, tokens: &[SpannedToken]) -> String {
    slice_source_ref(src, tokens).trim().to_owned()
}

fn slice_source_ref<'a>(src: &'a str, tokens: &[SpannedToken]) -> &'a str {
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return "";
    };
    let start = first.span.offset;
    let end = last.span.offset + last.span.len;
    src.get(start..end).unwrap_or("")
}

fn trim_ws(tokens: &[SpannedToken]) -> &[SpannedToken] {
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    &tokens[start..end]
}

fn skip_ws_and_semis(tokens: &[SpannedToken], pos: &mut usize) {
    while matches!(
        tokens.get(*pos),
        Some(SpannedToken {
            token: CssToken::Whitespace | CssToken::Semicolon,
            ..
        })
    ) {
        *pos += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{ColorSpace, CssColor};

    #[test]
    fn parses_inline_style_with_important_and_color_mix() {
        let decls = parse_inline_style(
            "background: color-mix(in oklab, var(--color-brand) 12%, transparent); padding: 8px !important;",
        )
        .unwrap();
        assert_eq!(decls.len(), 2);
        assert_eq!(decls[0].property, "background");
        assert!(!decls[0].important);
        assert!(matches!(
            decls[0].value,
            CssValue::Color(CssColor::ColorMix {
                space: ColorSpace::Oklab,
                ..
            })
        ));
        assert_eq!(decls[1].property, "padding");
        assert!(decls[1].important);
    }

    #[test]
    fn parses_design_doc_css_block_end_to_end() {
        let css = r#"
            .card { --sheen: oklch(1 0 0 / 0.35); }
            [data-slot="row"]:has(:checked) [data-slot="label"] { color: var(--color-brand); }
            @container (width >= 30rem) {
                [data-slot="rows"] { grid-template-columns: repeat(2, minmax(0, 1fr)); }
            }
            @media (prefers-reduced-motion: reduce) {
                [data-slot="progress"]::after { animation: none; }
            }
            @keyframes sheen {
                from { translate: -100% 0; }
                to { translate: 100% 0; }
            }
            @property --sheen {
                syntax: "<color>";
                inherits: false;
                initial-value: transparent;
            }
        "#;
        let sheet = parse_stylesheet(css, SelectorProfile::Restricted).unwrap();
        assert_eq!(sheet.hooks, vec!["card"]);
        assert_eq!(sheet.rules.len(), 6);
        assert!(matches!(sheet.rules[4], ParsedRule::Keyframes(_)));
        assert!(matches!(sheet.rules[5], ParsedRule::Property(_)));
    }

    #[test]
    fn rejects_important_in_property_and_keyframes_and_unknown_at_rules() {
        assert!(
            parse_stylesheet(
                "@property --x { syntax: \"*\"; inherits: false !important; }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@keyframes k { from { opacity: 0 !important; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@layer custom { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
    }

    #[test]
    fn parse_css_tokens_handles_proc_macro_spacing_rules() {
        use crate::syntax::{Delimiter, Spacing, Token};

        // 模拟 proc_macro2 规则：仅连续 Punct 之间标 Joint，其余均为 Alone。
        let p = |ch: char| Token::Punct {
            ch,
            spacing: Spacing::Alone,
        };
        let pj = |ch: char| Token::Punct {
            ch,
            spacing: Spacing::Joint,
        };
        let id = |s: &str| Token::Ident(s.to_owned());
        let lit = |s: &str| Token::Literal(s.to_owned());

        let tokens = vec![
            // .my-card:hover { background-color: var(--accent); width: calc(100% - 8px); opacity: 50% !important; }
            p('.'),
            id("my"),
            p('-'),
            id("card"),
            p(':'),
            id("hover"),
            Token::Group {
                delimiter: Delimiter::Brace,
                tokens: vec![
                    id("background"),
                    p('-'),
                    id("color"),
                    p(':'),
                    id("var"),
                    Token::Group {
                        delimiter: Delimiter::Parenthesis,
                        tokens: vec![pj('-'), p('-'), id("accent")],
                    },
                    p(';'),
                    id("width"),
                    p(':'),
                    id("calc"),
                    Token::Group {
                        delimiter: Delimiter::Parenthesis,
                        tokens: vec![lit("100"), p('%'), p('-'), lit("8px")],
                    },
                    p(';'),
                    id("opacity"),
                    p(':'),
                    lit("50"),
                    p('%'),
                    p('!'),
                    id("important"),
                    p(';'),
                ],
            },
            // @supports (color: oklch(0.6 0.1 200)) and (not (display: grid)) { .card[data-state="open"] { color: #ff0000; } }
            p('@'),
            id("supports"),
            Token::Group {
                delimiter: Delimiter::Parenthesis,
                tokens: vec![
                    id("color"),
                    p(':'),
                    id("oklch"),
                    Token::Group {
                        delimiter: Delimiter::Parenthesis,
                        tokens: vec![lit("0.6"), lit("0.1"), lit("200")],
                    },
                ],
            },
            id("and"),
            Token::Group {
                delimiter: Delimiter::Parenthesis,
                tokens: vec![
                    id("not"),
                    Token::Group {
                        delimiter: Delimiter::Parenthesis,
                        tokens: vec![id("display"), p(':'), id("grid")],
                    },
                ],
            },
            Token::Group {
                delimiter: Delimiter::Brace,
                tokens: vec![
                    p('.'),
                    id("card"),
                    Token::Group {
                        delimiter: Delimiter::Bracket,
                        tokens: vec![id("data"), p('-'), id("state"), p('='), lit("\"open\"")],
                    },
                    Token::Group {
                        delimiter: Delimiter::Brace,
                        tokens: vec![id("color"), p(':'), p('#'), id("ff0000"), p(';')],
                    },
                ],
            },
        ];

        let sheet = parse_css_tokens(&tokens, SelectorProfile::Restricted).unwrap();
        assert_eq!(sheet.hooks, vec!["my-card", "card"]);
        assert_eq!(sheet.rules.len(), 2);
        let ParsedRule::Style { declarations, .. } = &sheet.rules[0] else {
            panic!("expected style rule");
        };
        assert_eq!(declarations.len(), 3);
        assert_eq!(declarations[0].property, "background-color");
        assert_eq!(declarations[1].property, "width");
        assert!(matches!(declarations[1].value, CssValue::Calc(_)));
        assert_eq!(declarations[2].property, "opacity");
        assert!(declarations[2].important);
    }
}
