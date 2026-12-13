//! `@container style(...)` 样式查询 AST、迭代式基础 trait 与解析器。
//!
//! 对齐 CSS Containment Level 3 `<style-query>` 语法，支持自定义属性存在性
//! （`style(--x)`）、值匹配（`style(--x: val)`）以及括号/布尔组合
//! （`not`/`and`/`or`）；标准属性与 `<general-enclosed>` 归为
//! [`StyleFeature::Unsupported`] 并在三值逻辑下求值为 `Unknown`。

use std::fmt;

use crate::at_rule::{MAX_CONDITION_OPS, MAX_QUERY_DEPTH};
use crate::at_rule_tokens::{
    find_top_level_colon, needs_comment_separator, skip_ws, take_paren, trim_ws,
};
use crate::lexer::{CssToken, ParseError, SpannedToken};

/// `@container style(...)` 单条样式查询特征。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StyleFeature {
    /// 自定义属性样式特征：`style(--name)`（`value: None`）或 `style(--name: value)`（`value: Some(...)`）。
    CustomProp {
        /// 自定义属性名（保留大小写，以 `--` 开头）。
        name: String,
        /// 期望匹配值；`None` 为存在性/非初始值布尔查询，`Some` 保留内部原始空白与记号分隔边界。
        value: Option<String>,
    },
    /// 标准属性样式查询或 `<general-enclosed>`（本引擎不求值，三值逻辑固定为 `Unknown`）。
    Unsupported,
}

/// `@container style(...)` 布尔条件表达式树（迭代式 `Drop`/`Clone`/`PartialEq`/`Debug`）。
pub enum StyleCondition {
    /// 单个样式特征。
    Feature(StyleFeature),
    /// `not <style-in-parens>`。
    Not(Box<StyleCondition>),
    /// 同层由 `and` 连接的合取条件。
    And(Vec<StyleCondition>),
    /// 同层由 `or` 连接的析取条件。
    Or(Vec<StyleCondition>),
}

impl Drop for StyleCondition {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Feature(_) => return,
            Self::Not(inner) => {
                let dummy = Self::And(Vec::new());
                stack.push(std::mem::replace(inner.as_mut(), dummy));
            }
            Self::And(items) | Self::Or(items) => stack.append(items),
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Feature(_) => {}
                Self::Not(inner) => {
                    let dummy = Self::And(Vec::new());
                    stack.push(std::mem::replace(inner.as_mut(), dummy));
                }
                Self::And(items) | Self::Or(items) => stack.append(items),
            }
        }
    }
}

impl Clone for StyleCondition {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit(&'a StyleCondition),
            Not,
            And(usize),
            Or(usize),
        }
        let mut frames = vec![Frame::Visit(self)];
        let mut values = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit(node) => match node {
                    Self::Feature(f) => values.push(Self::Feature(f.clone())),
                    Self::Not(inner) => {
                        frames.push(Frame::Not);
                        frames.push(Frame::Visit(inner));
                    }
                    Self::And(items) => {
                        frames.push(Frame::And(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                    Self::Or(items) => {
                        frames.push(Frame::Or(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                },
                Frame::Not => {
                    let inner = values.pop().unwrap_or_else(|| Self::And(Vec::new()));
                    values.push(Self::Not(Box::new(inner)));
                }
                Frame::And(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::And(items));
                }
                Frame::Or(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::Or(items));
                }
            }
        }
        values.pop().unwrap_or_else(|| Self::And(Vec::new()))
    }
}

impl PartialEq for StyleCondition {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Self::Feature(fa), Self::Feature(fb)) => {
                    if fa != fb {
                        return false;
                    }
                }
                (Self::Not(ia), Self::Not(ib)) => stack.push((ia, ib)),
                (Self::And(va), Self::And(vb)) | (Self::Or(va), Self::Or(vb)) => {
                    if va.len() != vb.len() {
                        return false;
                    }
                    for (ia, ib) in va.iter().zip(vb.iter()).rev() {
                        stack.push((ia, ib));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl Eq for StyleCondition {}

impl fmt::Debug for StyleCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Node(&'a StyleCondition),
            Text(&'static str),
        }
        let mut stack = vec![Op::Node(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(text) => f.write_str(text)?,
                Op::Node(Self::Feature(feat)) => {
                    f.write_str("Feature(")?;
                    fmt::Debug::fmt(feat, f)?;
                    f.write_str(")")?;
                }
                Op::Node(Self::Not(inner)) => {
                    f.write_str("Not(")?;
                    stack.push(Op::Text(")"));
                    stack.push(Op::Node(inner));
                }
                Op::Node(Self::And(items)) => {
                    f.write_str("And([")?;
                    stack.push(Op::Text("])"));
                    for (idx, item) in items.iter().enumerate().rev() {
                        stack.push(Op::Node(item));
                        if idx > 0 {
                            stack.push(Op::Text(", "));
                        }
                    }
                }
                Op::Node(Self::Or(items)) => {
                    f.write_str("Or([")?;
                    stack.push(Op::Text("])"));
                    for (idx, item) in items.iter().enumerate().rev() {
                        stack.push(Op::Node(item));
                        if idx > 0 {
                            stack.push(Op::Text(", "));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoolOp {
    And,
    Or,
}

/// 解析 `style(...)` 内部的 `<style-query>`。
pub(crate) fn parse_style_query_condition(
    src: &str,
    tokens: &[SpannedToken],
    depth: usize,
    ops: &mut usize,
) -> Result<StyleCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@container style()` nesting exceeds maximum depth",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `style()` container query", 0));
    }
    // 含顶层冒号时按 `<style-feature>` 声明语法解析（如 `style(--x: 1)` / `style(color: red)`）。
    if find_top_level_colon(trimmed).is_some() {
        return Ok(StyleCondition::Feature(parse_style_feature(src, trimmed)));
    }
    // 单个标识符：自定义属性布尔查询 `style(--x)` 或不支持的标准属性布尔查询 `style(color)`。
    if let [
        SpannedToken {
            token: CssToken::Ident(name),
            span,
        },
    ] = trimmed
    {
        if name.eq_ignore_ascii_case("not") {
            return Err(ParseError::new(
                "dangling `not` in `@container style()`",
                span.offset,
            ));
        }
        if name.starts_with("--") && name.len() >= 3 {
            return Ok(StyleCondition::Feature(StyleFeature::CustomProp {
                name: name.clone(),
                value: None,
            }));
        }
        return Ok(StyleCondition::Feature(StyleFeature::Unsupported));
    }
    // `not <style-in-parens>`
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.first()
        && kw.eq_ignore_ascii_case("not")
    {
        let mut pos = 1;
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "dangling `not` in `@container style()`",
                trimmed[0].span.offset,
            ));
        }
        let inner = parse_style_in_parens(src, trimmed, &mut pos, depth + 1, ops)?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(ParseError::new(
                "unexpected token after `not (...)` in `@container style()`",
                extra.span.offset,
            ));
        }
        return Ok(StyleCondition::Not(Box::new(inner)));
    }
    // 括号组或未知函数构成的 `and`/`or` 链。
    if matches!(
        trimmed[0].token,
        CssToken::LeftParen | CssToken::Function(_)
    ) {
        return parse_style_chain(src, trimmed, depth, ops);
    }
    Ok(StyleCondition::Feature(StyleFeature::Unsupported))
}

fn parse_style_chain(
    src: &str,
    trimmed: &[SpannedToken],
    depth: usize,
    ops: &mut usize,
) -> Result<StyleCondition, ParseError> {
    let mut pos = 0;
    let mut items = Vec::new();
    let mut combinator: Option<BoolOp> = None;

    while pos < trimmed.len() {
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            break;
        }
        if !items.is_empty() {
            let Some(SpannedToken {
                token: CssToken::Ident(kw),
                span,
            }) = trimmed.get(pos)
            else {
                return Err(ParseError::new(
                    "expected `and` or `or` in `@container style()`",
                    trimmed[pos].span.offset,
                ));
            };
            let next_op = if kw.eq_ignore_ascii_case("and") {
                BoolOp::And
            } else if kw.eq_ignore_ascii_case("or") {
                BoolOp::Or
            } else {
                return Err(ParseError::new(
                    "expected `and` or `or` in `@container style()`",
                    span.offset,
                ));
            };
            if let Some(prev) = combinator
                && prev != next_op
            {
                return Err(ParseError::new(
                    "cannot mix `and` and `or` in `@container style()` without parentheses",
                    span.offset,
                ));
            }
            combinator = Some(next_op);
            *ops += 1;
            if *ops > MAX_CONDITION_OPS {
                return Err(ParseError::new(
                    "`@container` condition exceeds maximum operator count",
                    span.offset,
                ));
            }
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(ParseError::new(
                    "trailing `and`/`or` in `@container style()`",
                    span.offset,
                ));
            }
        }
        items.push(parse_style_in_parens(
            src,
            trimmed,
            &mut pos,
            depth + 1,
            ops,
        )?);
    }

    if items.len() == 1 {
        Ok(items.pop().expect("checked single item"))
    } else if combinator == Some(BoolOp::Or) {
        Ok(StyleCondition::Or(items))
    } else {
        Ok(StyleCondition::And(items))
    }
}

fn parse_style_in_parens(
    src: &str,
    trimmed: &[SpannedToken],
    pos: &mut usize,
    depth: usize,
    ops: &mut usize,
) -> Result<StyleCondition, ParseError> {
    if matches!(trimmed[*pos].token, CssToken::LeftParen) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        parse_style_query_condition(src, inner, depth, ops)
    } else if matches!(trimmed[*pos].token, CssToken::Function(_)) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let _inner = take_paren(trimmed, pos, open)?;
        Ok(StyleCondition::Feature(StyleFeature::Unsupported))
    } else {
        Err(ParseError::new(
            "expected `(...)` in `@container style()`",
            trimmed[*pos].span.offset,
        ))
    }
}

fn parse_style_feature(src: &str, trimmed: &[SpannedToken]) -> StyleFeature {
    let Some(colon_idx) = find_top_level_colon(trimmed) else {
        return StyleFeature::Unsupported;
    };
    let left = trim_ws(&trimmed[..colon_idx]);
    let [
        SpannedToken {
            token: CssToken::Ident(prop_name),
            ..
        },
    ] = left
    else {
        return StyleFeature::Unsupported;
    };
    if !prop_name.starts_with("--") || prop_name.len() < 3 {
        return StyleFeature::Unsupported;
    }
    let val_tokens = &trimmed[colon_idx + 1..];
    // 样式查询声明不允许 `!important` 或顶层分号；按 `<general-enclosed>` 归为 `Unsupported`。
    if has_top_level_semicolon(val_tokens) || ends_with_important(val_tokens) {
        return StyleFeature::Unsupported;
    }
    let raw = preserve_style_value_raw(src, val_tokens);
    StyleFeature::CustomProp {
        name: prop_name.clone(),
        value: Some(raw),
    }
}

fn has_top_level_semicolon(tokens: &[SpannedToken]) -> bool {
    let mut depth = 0usize;
    for tok in tokens {
        match tok.token {
            CssToken::LeftParen
            | CssToken::Function(_)
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Semicolon if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn ends_with_important(tokens: &[SpannedToken]) -> bool {
    let non_ws: Vec<&CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    matches!(
        non_ws.as_slice(),
        [.., CssToken::Delim('!'), CssToken::Ident(kw)] if kw.eq_ignore_ascii_case("important")
    )
}

fn preserve_style_value_raw(src: &str, tokens: &[SpannedToken]) -> String {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut prev: Option<&CssToken> = None;
    for tok in trimmed {
        if matches!(tok.token, CssToken::Whitespace) {
            if !matches!(prev, Some(CssToken::Whitespace)) {
                out.push_str(&src[tok.span.offset..tok.span.offset + tok.span.len]);
            }
            prev = Some(&tok.token);
        } else {
            if let Some(p) = prev
                && needs_comment_separator(p, &tok.token)
            {
                out.push_str("/**/");
            }
            out.push_str(&src[tok.span.offset..tok.span.offset + tok.span.len]);
            prev = Some(&tok.token);
        }
    }
    out
}
