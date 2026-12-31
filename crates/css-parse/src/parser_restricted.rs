//! `Restricted` 样式规则体的声明与嵌套 `@starting-style` 拆分器。

use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken};
use crate::parser::{ParsedDeclaration, trim_ws};
use zenui_css_value_parse::decls::{DeclListMode, is_raw_decl_start, parse_declaration_list};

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
