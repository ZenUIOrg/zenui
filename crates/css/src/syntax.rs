//! `css!` 块的词法单元与块结构扫描。
//!
//! 扫描器只回答两个问题：块的嵌套形状是不是样式表，以及样式规则的选择器声明了
//! 哪些 class hook。它不解释选择器与值的语法；那是后续解析器的职责。块结构在
//! 展开期校验，不合规的写法在这里被拒绝，运行时不会遇到半解析的样式表。

use std::fmt;

/// `css!` 块里的一枚词法单元。
pub enum Token {
    /// 标识符或关键字，例如 `card`、`hover`、`important`、`from`。
    Ident(String),
    /// 标点符号。
    Punct {
        /// 符号本身。
        ch: char,
        /// 与下一个符号是否连写：`::`、`--`、`>=` 的第一个符号是 [`Spacing::Joint`]。
        spacing: Spacing,
    },
    /// 字面量：数字、带单位的数值或字符串，保持源码拼写。
    Literal(String),
    /// 括号组。
    Group {
        /// 括号种类。
        delimiter: Delimiter,
        /// 组内的词法单元。
        tokens: Vec<Token>,
    },
}

impl Drop for Token {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        if let Self::Group { tokens, .. } = self {
            stack.append(tokens);
        }
        while let Some(mut tok) = stack.pop() {
            if let Self::Group { tokens, .. } = &mut tok {
                stack.append(tokens);
            }
        }
    }
}

impl Clone for Token {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit(&'a Token),
            FinishGroup { delimiter: Delimiter, len: usize },
        }
        let mut frames = vec![Frame::Visit(self)];
        let mut out: Vec<Token> = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit(tok) => match tok {
                    Self::Ident(s) => out.push(Self::Ident(s.clone())),
                    Self::Punct { ch, spacing } => out.push(Self::Punct {
                        ch: *ch,
                        spacing: *spacing,
                    }),
                    Self::Literal(s) => out.push(Self::Literal(s.clone())),
                    Self::Group { delimiter, tokens } => {
                        frames.push(Frame::FinishGroup {
                            delimiter: *delimiter,
                            len: tokens.len(),
                        });
                        for child in tokens.iter().rev() {
                            frames.push(Frame::Visit(child));
                        }
                    }
                },
                Frame::FinishGroup { delimiter, len } => {
                    let start = out.len().saturating_sub(len);
                    let tokens = out.split_off(start);
                    out.push(Self::Group { delimiter, tokens });
                }
            }
        }
        out.pop().unwrap_or(Self::Punct {
            ch: ' ',
            spacing: Spacing::Alone,
        })
    }
}

impl PartialEq for Token {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Self::Ident(sa), Self::Ident(sb)) | (Self::Literal(sa), Self::Literal(sb)) => {
                    if sa != sb {
                        return false;
                    }
                }
                (
                    Self::Punct {
                        ch: ca,
                        spacing: sa,
                    },
                    Self::Punct {
                        ch: cb,
                        spacing: sb,
                    },
                ) => {
                    if ca != cb || sa != sb {
                        return false;
                    }
                }
                (
                    Self::Group {
                        delimiter: da,
                        tokens: ta,
                    },
                    Self::Group {
                        delimiter: db,
                        tokens: tb,
                    },
                ) => {
                    if da != db || ta.len() != tb.len() {
                        return false;
                    }
                    for (xa, xb) in ta.iter().zip(tb.iter()).rev() {
                        stack.push((xa, xb));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}
impl Eq for Token {}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Tok(&'a Token),
            Text(&'static str),
        }
        let mut stack = vec![Op::Tok(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(s) => f.write_str(s)?,
                Op::Tok(tok) => match tok {
                    Self::Ident(s) => write!(f, "Ident({s:?})")?,
                    Self::Punct { ch, spacing } => {
                        write!(f, "Punct {{ ch: {ch:?}, spacing: {spacing:?} }}")?
                    }
                    Self::Literal(s) => write!(f, "Literal({s:?})")?,
                    Self::Group { delimiter, tokens } => {
                        write!(f, "Group {{ delimiter: {delimiter:?}, tokens: [")?;
                        stack.push(Op::Text("] }"));
                        for (idx, child) in tokens.iter().enumerate().rev() {
                            stack.push(Op::Tok(child));
                            if idx > 0 {
                                stack.push(Op::Text(", "));
                            }
                        }
                    }
                },
            }
        }
        Ok(())
    }
}

/// 标点与下一个 token 之间是否有空白。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spacing {
    /// 紧贴下一个 token。
    Joint,
    /// 与下一个 token 之间有空白或分隔。
    Alone,
}

/// 括号组的种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delimiter {
    /// 圆括号。
    Parenthesis,
    /// 方括号。
    Bracket,
    /// 花括号。
    Brace,
}

/// 一个 `css!` 块声明的 class hook：样式规则选择器里出现的 `.name`，
/// 按首次出现的顺序去重。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hooks {
    names: Vec<String>,
}

impl Hooks {
    /// hook 名，按首次出现顺序。
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// 是否声明了某个 hook。
    pub fn contains(&self, name: &str) -> bool {
        self.names.iter().any(|declared| declared == name)
    }

    /// 声明的 hook 数。
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// 没有声明任何 hook。
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

impl IntoIterator for Hooks {
    type Item = String;
    type IntoIter = std::vec::IntoIter<String>;

    fn into_iter(self) -> Self::IntoIter {
        self.names.into_iter()
    }
}

/// 块结构不符合样式表形状。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    message: String,
    path: Vec<usize>,
}

impl SyntaxError {
    /// 面向使用者的诊断文本。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 出错 token 在块里的位置：每一层括号组内的下标，从最外层开始。
    pub fn path(&self) -> &[usize] {
        &self.path
    }

    fn new(message: impl Into<String>, path: Vec<usize>) -> Self {
        Self {
            message: message.into(),
            path,
        }
    }
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SyntaxError {}

/// 扫描一个 `css!` 块：校验块结构并收集样式规则声明的 class hook。
///
/// 接受的形状是「规则列表」：样式规则是「选择器 + 声明块」，声明块里只有声明；
/// 条件 at-rule（`@media`、`@container`、`@supports`、`@starting-style`）包含
/// 规则，`@keyframes` 包含关键帧块，`@property` 包含声明。其余 at-rule 与声明块里
/// 的嵌套规则都被拒绝。注释在进入宏之前已被 Rust 的词法器丢弃，不会出现在
/// token 流里。
///
/// # Errors
///
/// 块结构不合规时返回 [`SyntaxError`]，`path` 指向出错的 token。
pub fn scan(tokens: &[Token]) -> Result<Hooks, SyntaxError> {
    let mut scanner = Scanner { names: Vec::new() };
    scanner.sheet(tokens, &[])?;
    Ok(Hooks {
        names: scanner.names,
    })
}

struct Scanner {
    names: Vec<String>,
}

const MAX_SCAN_DEPTH: usize = 64;

impl Scanner {
    fn sheet(&mut self, tokens: &[Token], base: &[usize]) -> Result<(), SyntaxError> {
        if base.len() >= MAX_SCAN_DEPTH {
            return Err(SyntaxError::new(
                "at-rule nesting exceeds maximum depth",
                base.to_vec(),
            ));
        }
        let mut index = 0;
        while index < tokens.len() {
            index = self.rule(tokens, index, base)?;
        }
        Ok(())
    }

    /// 解析从 `start` 开始的一条规则，返回下一条规则的起点。
    fn rule(
        &mut self,
        tokens: &[Token],
        start: usize,
        base: &[usize],
    ) -> Result<usize, SyntaxError> {
        if is_punct(tokens, start, '@') {
            let Some((name, next)) = dashed_name(tokens, start + 1) else {
                return Err(SyntaxError::new(
                    "`@` must be followed by an at-rule name",
                    at(base, start + 1),
                ));
            };
            let mut index = next;
            loop {
                match tokens.get(index) {
                    None => {
                        return Err(SyntaxError::new(
                            format!("`@{name}` has no block"),
                            at(base, start),
                        ));
                    }
                    Some(Token::Group {
                        delimiter: Delimiter::Brace,
                        tokens: block,
                    }) => {
                        let path = at(base, index);
                        match name.to_ascii_lowercase().as_str() {
                            "media" | "container" | "supports" | "starting-style" => {
                                self.sheet(block, &path)?
                            }
                            "keyframes" => self.keyframes(block, &path)?,
                            "property" => self.declarations(block, &path)?,
                            _ => {
                                return Err(SyntaxError::new(
                                    format!("unsupported at-rule `@{name}`"),
                                    at(base, start),
                                ));
                            }
                        }
                        return Ok(index + 1);
                    }
                    Some(Token::Punct { ch: ';', .. }) => {
                        return Err(SyntaxError::new(
                            format!("`@{name}` must have a block"),
                            at(base, index),
                        ));
                    }
                    Some(_) => index += 1,
                }
            }
        }

        let mut index = start;
        loop {
            match tokens.get(index) {
                None => {
                    return Err(SyntaxError::new(
                        "expected a `{ … }` block after the selector",
                        at(base, start),
                    ));
                }
                Some(Token::Group {
                    delimiter: Delimiter::Brace,
                    tokens: block,
                }) => {
                    if index == start {
                        return Err(SyntaxError::new(
                            "expected a selector before `{`",
                            at(base, index),
                        ));
                    }
                    self.hooks(&tokens[start..index]);
                    self.declarations(block, &at(base, index))?;
                    return Ok(index + 1);
                }
                Some(Token::Punct { ch: ';', .. }) => {
                    return Err(SyntaxError::new(
                        "unexpected `;` outside a declaration block",
                        at(base, index),
                    ));
                }
                Some(_) => index += 1,
            }
        }
    }

    fn keyframes(&mut self, tokens: &[Token], base: &[usize]) -> Result<(), SyntaxError> {
        let mut index = 0;
        while index < tokens.len() {
            let start = index;
            loop {
                match tokens.get(index) {
                    None => {
                        return Err(SyntaxError::new(
                            "expected a `{ … }` block after the keyframe selector",
                            at(base, start),
                        ));
                    }
                    Some(Token::Group {
                        delimiter: Delimiter::Brace,
                        tokens: block,
                    }) => {
                        if index == start {
                            return Err(SyntaxError::new(
                                "expected a keyframe selector before `{`",
                                at(base, index),
                            ));
                        }
                        self.declarations(block, &at(base, index))?;
                        index += 1;
                        break;
                    }
                    Some(Token::Punct { ch: ';', .. }) => {
                        return Err(SyntaxError::new(
                            "unexpected `;` between keyframes",
                            at(base, index),
                        ));
                    }
                    Some(_) => index += 1,
                }
            }
        }
        Ok(())
    }

    fn declarations(&mut self, tokens: &[Token], base: &[usize]) -> Result<(), SyntaxError> {
        let mut index = 0;
        while index < tokens.len() {
            if starts_nested_rule(tokens, index) {
                return Err(SyntaxError::new(
                    "nested rules are not supported inside a declaration block",
                    at(base, index),
                ));
            }
            self.property(tokens, &mut index, base)?;
            // 值一直读到 `;`；块尾的最后一条声明可以省略分号。
            while index < tokens.len() {
                match &tokens[index] {
                    Token::Punct { ch: ';', .. } => {
                        index += 1;
                        break;
                    }
                    Token::Group {
                        delimiter: Delimiter::Brace,
                        ..
                    } => {
                        return Err(SyntaxError::new(
                            "nested rules are not supported inside a declaration block",
                            at(base, index),
                        ));
                    }
                    _ => index += 1,
                }
            }
        }
        Ok(())
    }

    /// 读一条声明的属性名与冒号，把 `index` 推进到值的位置。
    fn property(
        &self,
        tokens: &[Token],
        index: &mut usize,
        base: &[usize],
    ) -> Result<(), SyntaxError> {
        let start = *index;
        let Some((name, next)) = dashed_name(tokens, start) else {
            return Err(SyntaxError::new(
                "expected a property name",
                at(base, start),
            ));
        };
        if !is_punct(tokens, next, ':') {
            return Err(SyntaxError::new(
                format!("expected `:` after property `{name}`"),
                at(base, next),
            ));
        }
        *index = next + 1;
        Ok(())
    }

    /// 收集选择器里的 class hook；函数式伪类与 `:is()` 等参数里的也算（迭代遍历避免深层分组栈溢出）。
    fn hooks(&mut self, tokens: &[Token]) {
        let mut stack = vec![tokens];
        while let Some(slice) = stack.pop() {
            let mut index = 0;
            while index < slice.len() {
                match &slice[index] {
                    Token::Group { tokens: inner, .. } => {
                        stack.push(&slice[index + 1..]);
                        stack.push(inner);
                        break;
                    }
                    Token::Punct { ch: '.', .. } => {
                        if let Some((name, _)) = dashed_name(slice, index + 1)
                            && !self.names.contains(&name)
                        {
                            self.names.push(name);
                        }
                    }
                    _ => {}
                }
                index += 1;
            }
        }
    }
}

fn is_punct(tokens: &[Token], index: usize, ch: char) -> bool {
    matches!(tokens.get(index), Some(Token::Punct { ch: found, .. }) if *found == ch)
}

/// 读一个由标识符与连字符组成的 CSS 名字，返回名字与下一个 token 的下标。
///
/// Rust 的词法把 `font-size` 切成 `font`、`-`、`size`，把 `my-card-2xl` 切成
/// `my`、`-`、`card`、`-`、`2xl`；这里把它们接回 CSS 的名字。可选的前缀是
/// `--`（自定义属性）或 `-`（厂商前缀）。
fn dashed_name(tokens: &[Token], start: usize) -> Option<(String, usize)> {
    let mut index = start;
    let mut name = String::new();
    if is_punct(tokens, index, '-') {
        name.push('-');
        index += 1;
        if is_punct(tokens, index, '-') {
            name.push('-');
            index += 1;
        }
    }
    match tokens.get(index) {
        Some(Token::Ident(part)) | Some(Token::Literal(part)) => {
            name.push_str(part);
            index += 1;
        }
        _ => return None,
    }
    while is_punct(tokens, index, '-') {
        match tokens.get(index + 1) {
            Some(Token::Ident(part)) | Some(Token::Literal(part)) => {
                name.push('-');
                name.push_str(part);
                index += 2;
            }
            _ => break,
        }
    }
    Some((name, index))
}

/// 声明块里以这些 token 开头的只可能是嵌套规则：`&`、类型、class、id、伪类、
/// 通用选择器、属性选择器与嵌套 at-rule。
fn starts_nested_rule(tokens: &[Token], index: usize) -> bool {
    match tokens.get(index) {
        Some(Token::Punct { ch, .. }) => matches!(ch, '&' | '.' | '#' | '*' | ':' | '|' | '@'),
        Some(Token::Group {
            delimiter: Delimiter::Bracket,
            ..
        }) => true,
        _ => false,
    }
}

fn at(base: &[usize], index: usize) -> Vec<usize> {
    let mut path = base.to_vec();
    path.push(index);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的词法切分：标识符、数字与字符串字面量、单字符标点与括号组。
    /// 标点的连写只看它与下一个字符之间有没有空白。
    fn lex(source: &str) -> Vec<Token> {
        let chars: Vec<char> = source.chars().collect();
        let mut tokens = Vec::new();
        let mut index = 0;
        while index < chars.len() {
            let ch = chars[index];
            if ch.is_whitespace() {
                index += 1;
            } else if ch.is_ascii_alphabetic() || ch == '_' {
                let start = index;
                while index < chars.len()
                    && (chars[index].is_ascii_alphanumeric() || chars[index] == '_')
                {
                    index += 1;
                }
                tokens.push(Token::Ident(chars[start..index].iter().collect()));
            } else if ch.is_ascii_digit() {
                let start = index;
                while index < chars.len()
                    && (chars[index].is_ascii_alphanumeric()
                        || chars[index] == '.'
                        || chars[index] == '%')
                {
                    index += 1;
                }
                tokens.push(Token::Literal(chars[start..index].iter().collect()));
            } else if ch == '"' {
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '"' {
                    index += 1;
                }
                index += 1;
                tokens.push(Token::Literal(chars[start..index].iter().collect()));
            } else if matches!(ch, '(' | '[' | '{') {
                let (delimiter, closer) = match ch {
                    '(' => (Delimiter::Parenthesis, ')'),
                    '[' => (Delimiter::Bracket, ']'),
                    _ => (Delimiter::Brace, '}'),
                };
                let mut depth = 1;
                let start = index + 1;
                let mut end = start;
                while depth > 0 {
                    match chars[end] {
                        c if c == ch => depth += 1,
                        c if c == closer => depth -= 1,
                        _ => {}
                    }
                    if depth > 0 {
                        end += 1;
                    }
                }
                tokens.push(Token::Group {
                    delimiter,
                    tokens: lex(&chars[start..end].iter().collect::<String>()),
                });
                index = end + 1;
            } else {
                let spacing = if index + 1 < chars.len() && !chars[index + 1].is_whitespace() {
                    Spacing::Joint
                } else {
                    Spacing::Alone
                };
                tokens.push(Token::Punct { ch, spacing });
                index += 1;
            }
        }
        tokens
    }

    fn hooks(source: &str) -> Vec<String> {
        scan(&lex(source)).expect("valid block").names().to_vec()
    }

    fn error(source: &str) -> SyntaxError {
        scan(&lex(source)).expect_err("invalid block")
    }

    #[test]
    fn class_selectors_become_hooks_in_first_seen_order() {
        assert_eq!(
            hooks(".card { color: red; } .row:hover { color: blue; } .card { color: green; }"),
            ["card", "row"],
        );
    }

    #[test]
    fn hooks_inside_functional_pseudo_classes_count() {
        assert_eq!(
            hooks(
                "[data-slot=\"row\"]:has(:checked) [data-slot=\"label\"] { color: red; } :is(.a, .b) { color: red; }"
            ),
            ["a", "b"],
        );
    }

    #[test]
    fn declarations_do_not_contribute_hooks() {
        assert_eq!(
            hooks(".card { background: url(foo.png); margin: -1.5rem; }"),
            ["card"],
        );
    }

    #[test]
    fn hyphenated_and_numeric_class_names_are_joined() {
        assert_eq!(
            hooks(".my-card-2xl { color: red; } .a-b .c { color: red; }"),
            ["my-card-2xl", "a-b", "c"],
        );
    }

    #[test]
    fn hyphenated_property_and_at_rule_names_are_joined() {
        assert_eq!(
            hooks(
                "@starting-style { .card { font-size: 1rem; --tw-foo-1: red; -webkit-mask: none; } }"
            ),
            ["card"],
        );
    }

    #[test]
    fn conditional_at_rules_contain_rules_and_keyframes_do_not() {
        assert_eq!(
            hooks(
                "@media (width >= 30rem) { .rows { color: red; } } @keyframes sheen { from { translate: -100% 0; } to { translate: 100% 0; } }"
            ),
            ["rows"],
        );
    }

    #[test]
    fn property_at_rule_holds_declarations() {
        assert_eq!(
            hooks("@property --sheen { syntax: \"*\"; inherits: false; initial-value: red; }"),
            Vec::<String>::new(),
        );
    }

    #[test]
    fn custom_properties_and_important_are_declarations() {
        assert_eq!(
            hooks(".card { --sheen: oklch(1 0 0 / 0.35); color: red !important; }"),
            ["card"],
        );
    }

    #[test]
    fn the_last_declaration_may_omit_its_semicolon() {
        assert_eq!(hooks(".card { color: red }"), ["card"]);
    }

    #[test]
    fn unsupported_at_rules_are_rejected() {
        let error = error("@layer components { .card { color: red; } }");
        assert_eq!(error.message(), "unsupported at-rule `@layer`");
        assert_eq!(error.path(), [0]);
    }

    /// 支持的 at-rule 只有 `@media`、`@container`、`@supports`、
    /// `@starting-style`、`@keyframes` 与 `@property`。
    #[test]
    fn font_face_and_page_are_rejected() {
        let font_face = error("@font-face { font-family: Zen; }");
        assert_eq!(font_face.message(), "unsupported at-rule `@font-face`");
        assert_eq!(font_face.path(), [0]);
        let page = error("@page { margin: 1cm; }");
        assert_eq!(page.message(), "unsupported at-rule `@page`");
        assert_eq!(page.path(), [0]);
    }

    #[test]
    fn nested_rules_are_rejected() {
        let ampersand = error(".card { &:hover { color: red; } }");
        assert_eq!(
            ampersand.message(),
            "nested rules are not supported inside a declaration block",
        );
        assert_eq!(ampersand.path(), [2, 0]);
        let type_selector = error(".card { a:hover { color: red; } }");
        assert_eq!(
            type_selector.message(),
            "nested rules are not supported inside a declaration block",
        );
        assert_eq!(type_selector.path(), [2, 3]);
    }

    #[test]
    fn a_missing_colon_is_rejected() {
        let error = error(".card { color red; }");
        assert_eq!(error.message(), "expected `:` after property `color`");
        assert_eq!(error.path(), [2, 1]);
    }

    #[test]
    fn a_missing_block_is_rejected() {
        let error = error(".card");
        assert_eq!(
            error.message(),
            "expected a `{ … }` block after the selector"
        );
        assert_eq!(error.path(), [0]);
    }

    #[test]
    fn at_rules_without_a_block_are_rejected() {
        let error = error("@import \"tailwindcss\";");
        assert_eq!(error.message(), "`@import` must have a block");
        assert_eq!(error.path(), [3]);
    }

    #[test]
    fn supported_at_rules_are_ascii_case_insensitive() {
        assert_eq!(
            hooks(
                r#"
                @MEDIA (min-width: 40rem) { .card { color: red; } }
                @SUPPORTS (DISPLAY: flex) { .flex { display: flex; } }
                @CONTAINER (width >= 30rem) { .box { padding: 1rem; } }
                @STARTING-STYLE { .fade { opacity: 0; } }
                @KEYFRAMES spin { from { opacity: 0; } to { opacity: 1; } }
                @PROPERTY --x { SYNTAX: "*"; INHERITS: false; INITIAL-VALUE: 10px; }
                "#,
            ),
            ["card", "flex", "box", "fade"],
        );
    }
}
