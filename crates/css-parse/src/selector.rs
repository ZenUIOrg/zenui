//! CSS 选择器解析器与特异性入口。

use crate::lexer::{
    CssToken, DelimKind, ParseError, SpannedToken, step_delim, tokenize, tokenize_tolerant_checked,
};
pub use zenui_css_ir::selector::*;

/// 解析逗号分隔的选择器列表。
///
/// # Errors
///
/// 语法非法、嵌套超限或命中当前 [`SelectorProfile`] 拒绝的选择器形式时返回 [`ParseError`]。
pub fn parse_selector_list(
    input: &str,
    profile: SelectorProfile,
) -> Result<SelectorList, ParseError> {
    let tokens = if profile == SelectorProfile::FullCascade {
        let (toks, eof_unclosed) = tokenize_tolerant_checked(input);
        if eof_unclosed {
            return Err(ParseError::new("unterminated CSS token in selector", 0));
        }
        toks
    } else {
        tokenize(input)?
    };
    parse_selector_list_tokens(&tokens, profile)
}

/// 从已切分的记号流解析逗号分隔的选择器列表（供 `FullCascade` 样式表复用容错词法流）。
///
/// # Errors
///
/// 语法非法、嵌套超限或命中当前 [`SelectorProfile`] 拒绝的选择器形式时返回 [`ParseError`]。
pub fn parse_selector_list_tokens(
    tokens: &[SpannedToken],
    profile: SelectorProfile,
) -> Result<SelectorList, ParseError> {
    let mut parser = SelectorParser::new(tokens, profile, false, 0);
    let list = parser.parse_list()?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    Ok(list)
}

/// 解析选择器列表，且 `:is()`/`:where()` 按非容错规则严格校验。
///
/// 供 `CapabilityProfile::Current` 与 `@supports selector(...)` 等需要拒绝非法分支的场景使用。
///
/// # Errors
///
/// 语法非法、`:is()`/`:where()` 为空或含非法分支时返回 [`ParseError`]。
pub fn parse_selector_list_unforgiving(
    input: &str,
    profile: SelectorProfile,
) -> Result<SelectorList, ParseError> {
    let tokens = tokenize(input)?;
    let mut parser = SelectorParser::new_with_forgiving(&tokens, profile, false, 0, false);
    let list = parser.parse_list()?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    Ok(list)
}

/// 在 [`SelectorProfile::Restricted`] 非容错档位下解析选择器列表，并仅额外放行 `&` 嵌套占位符。
///
/// 供 `CapabilityMatrix::CURRENT` 校验 Tailwind 任意变体使用：绝不把解析档位升级为
/// [`SelectorProfile::FullCascade`]，从解析期杜绝 `FullCascade` 扩展语法穿透生产门禁。
///
/// # Errors
///
/// 语法非法、`:is()`/`:where()` 为空或含非法分支、或命中受限档位外选择器时返回 [`ParseError`]。
pub fn parse_selector_list_restricted_with_nesting(
    input: &str,
) -> Result<SelectorList, ParseError> {
    let tokens = tokenize(input)?;
    let mut parser =
        SelectorParser::new_with_forgiving(&tokens, SelectorProfile::Restricted, false, 0, false);
    parser.allow_nesting = true;
    let list = parser.parse_list()?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    Ok(list)
}

/// 解析单个复杂选择器（不允许顶层逗号），且 `:is()`/`:where()` 按非容错规则严格校验。
///
/// 供 `@supports selector(...)` 等需要按 CSS Conditional Rules 4 非容错语义判定支持度的调用方使用。
///
/// # Errors
///
/// 语法非法、包含多个逗号分支、`:is()`/`:where()` 为空或含非法分支时返回 [`ParseError`]。
pub fn parse_complex_selector_unforgiving(
    input: &str,
    profile: SelectorProfile,
) -> Result<ComplexSelector, ParseError> {
    let tokens = tokenize(input)?;
    let mut parser = SelectorParser::new_strict_supports(&tokens, profile);
    let list = parser.parse_list()?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    if list.selectors.len() != 1 {
        return Err(ParseError::new("expected a single selector without `,`", 0));
    }
    Ok(list.selectors.into_iter().next().expect("checked length 1"))
}

/// 解析单个复杂选择器（不允许顶层逗号）。
///
/// # Errors
///
/// 语法非法、包含多个逗号分支或命中当前 [`SelectorProfile`] 拒绝形式时返回 [`ParseError`]。
pub fn parse_complex_selector(
    input: &str,
    profile: SelectorProfile,
) -> Result<ComplexSelector, ParseError> {
    let list = parse_selector_list(input, profile)?;
    if list.selectors.len() != 1 {
        return Err(ParseError::new("expected a single selector without `,`", 0));
    }
    Ok(list.selectors.into_iter().next().expect("checked length 1"))
}

/// 在 `FullCascade` 下解析 CSS Nesting Level 1 相对选择器列表（供测试直接调用）。
#[cfg(test)]
pub(crate) fn parse_nested_selector_list(input: &str) -> Result<Vec<RelativeSelector>, ParseError> {
    let (tokens, eof_unclosed) = tokenize_tolerant_checked(input);
    if eof_unclosed {
        return Err(ParseError::new("unterminated CSS token in selector", 0));
    }
    parse_nested_selector_list_tokens(&tokens)
}

/// 在 `FullCascade` 下从容错词法流解析 CSS Nesting Level 1 相对选择器列表（允许前导 `>` / `+` / `~` 及伪元素）。
pub(crate) fn parse_nested_selector_list_tokens(
    tokens: &[SpannedToken],
) -> Result<Vec<RelativeSelector>, ParseError> {
    let mut parser = SelectorParser::new(tokens, SelectorProfile::FullCascade, false, 0);
    let mut out = Vec::new();
    loop {
        parser.skip_ws();
        let leading = parser.parse_combinator_delim();
        let selector = parser.parse_complex()?;
        out.push(RelativeSelector { leading, selector });
        parser.skip_ws();
        if matches!(
            parser.peek(),
            Some(SpannedToken {
                token: CssToken::Comma,
                ..
            })
        ) {
            parser.pos += 1;
        } else {
            break;
        }
    }
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token in selector: {:?}", tok.token),
            tok.span.offset,
        ));
    }
    Ok(out)
}

pub(crate) struct SelectorParser<'a> {
    pub(crate) tokens: &'a [SpannedToken],
    pub(crate) pos: usize,
    pub(crate) profile: SelectorProfile,
    allow_nesting: bool,
    disallow_has: bool,
    compound_only: bool,
    depth: usize,
    forgiving: bool,
    strict_known_pseudos: bool,
    trailing_policy: Option<TrailingPseudoPolicy>,
}

impl<'a> SelectorParser<'a> {
    fn new(
        tokens: &'a [SpannedToken],
        profile: SelectorProfile,
        disallow_has: bool,
        depth: usize,
    ) -> Self {
        Self::new_with_forgiving(
            tokens,
            profile,
            disallow_has,
            depth,
            profile == SelectorProfile::FullCascade,
        )
    }

    fn new_with_forgiving(
        tokens: &'a [SpannedToken],
        profile: SelectorProfile,
        disallow_has: bool,
        depth: usize,
        forgiving: bool,
    ) -> Self {
        Self::new_full(tokens, profile, disallow_has, depth, forgiving, false)
    }

    fn new_strict_supports(tokens: &'a [SpannedToken], profile: SelectorProfile) -> Self {
        Self::new_full(tokens, profile, false, 0, false, true)
    }

    fn new_full(
        tokens: &'a [SpannedToken],
        profile: SelectorProfile,
        disallow_has: bool,
        depth: usize,
        forgiving: bool,
        strict_known_pseudos: bool,
    ) -> Self {
        Self {
            tokens,
            pos: 0,
            profile,
            allow_nesting: profile == SelectorProfile::FullCascade,
            disallow_has,
            compound_only: false,
            depth,
            forgiving,
            strict_known_pseudos,
            trailing_policy: None,
        }
    }

    fn child_parser(
        &self,
        tokens: &'a [SpannedToken],
        disallow_has: bool,
        compound_only: bool,
        inherit_trailing_policy: bool,
    ) -> Self {
        Self {
            tokens,
            pos: 0,
            profile: self.profile,
            allow_nesting: self.allow_nesting,
            disallow_has,
            compound_only,
            depth: self.depth + 1,
            forgiving: self.forgiving,
            strict_known_pseudos: self.strict_known_pseudos,
            trailing_policy: if inherit_trailing_policy {
                self.trailing_policy
            } else {
                None
            },
        }
    }

    pub(crate) fn peek(&self) -> Option<&'a SpannedToken> {
        self.tokens.get(self.pos)
    }

    pub(crate) fn current_offset(&self) -> usize {
        self.peek()
            .map(|t| t.span.offset)
            .or_else(|| self.tokens.last().map(|t| t.span.offset + t.span.len))
            .unwrap_or(0)
    }

    pub(crate) fn bump(&mut self) -> Option<&'a SpannedToken> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    pub(crate) fn skip_ws(&mut self) -> bool {
        let mut skipped = false;
        while matches!(
            self.peek(),
            Some(SpannedToken {
                token: CssToken::Whitespace,
                ..
            })
        ) {
            self.pos += 1;
            skipped = true;
        }
        skipped
    }

    fn parse_list(&mut self) -> Result<SelectorList, ParseError> {
        let mut selectors = Vec::new();
        loop {
            self.skip_ws();
            selectors.push(self.parse_complex()?);
            self.skip_ws();
            if matches!(
                self.peek(),
                Some(SpannedToken {
                    token: CssToken::Comma,
                    ..
                })
            ) {
                self.pos += 1;
            } else {
                break;
            }
        }
        Ok(SelectorList { selectors })
    }

    fn parse_combinator_delim(&mut self) -> Option<Combinator> {
        let comb = match self.peek().map(|t| &t.token) {
            Some(CssToken::Delim('>')) => Combinator::Child,
            Some(CssToken::Delim('+')) => Combinator::NextSibling,
            Some(CssToken::Delim('~')) => Combinator::SubsequentSibling,
            _ => return None,
        };
        self.pos += 1;
        self.skip_ws();
        Some(comb)
    }

    fn parse_complex(&mut self) -> Result<ComplexSelector, ParseError> {
        self.skip_ws();
        let head = self.parse_compound()?;
        let mut tail = Vec::new();
        loop {
            let had_ws = self.skip_ws();
            let combinator = if let Some(comb) = self.parse_combinator_delim() {
                Some(comb)
            } else {
                match self.peek().map(|t| &t.token) {
                    Some(CssToken::Comma | CssToken::RightParen) | None => None,
                    Some(_) if had_ws => Some(Combinator::Descendant),
                    Some(other) => {
                        return Err(ParseError::new(
                            format!("unexpected token `{other:?}` in selector"),
                            self.current_offset(),
                        ));
                    }
                }
            };
            let Some(combinator) = combinator else {
                break;
            };
            let prev_has_pseudo_element = tail.last().map_or(
                head.pseudo_element.is_some(),
                |(_, c): &(Combinator, CompoundSelector)| c.pseudo_element.is_some(),
            );
            if prev_has_pseudo_element {
                return Err(ParseError::new(
                    "pseudo-element cannot appear before a selector combinator",
                    self.current_offset(),
                ));
            }
            if tail.len() >= MAX_COMBINATOR_CHAIN {
                return Err(ParseError::new(
                    "selector combinator chain exceeds maximum length",
                    self.current_offset(),
                ));
            }
            let next = self.parse_compound()?;
            tail.push((combinator, next));
        }
        Ok(ComplexSelector { head, tail })
    }

    fn parse_compound(&mut self) -> Result<CompoundSelector, ParseError> {
        let start = self.current_offset();
        // 可选前导元素类型、`*` 或命名空间前缀（不能出现在 `&` 或其他简单选择器之后）。
        let element = self.parse_leading_element_selector()?;
        let mut simples = Vec::new();
        let mut pseudo_element = None;
        let mut pseudo_chain_depth = 0usize;

        while let Some(tok) = self.peek() {
            match &tok.token {
                CssToken::Delim('&') if self.allow_nesting => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "nesting selector `&` cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    self.pos += 1;
                    simples.push(SimpleSelector::Nesting);
                }
                CssToken::Delim('.') => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "class selector cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    self.pos += 1;
                    let Some(SpannedToken {
                        token: CssToken::Ident(name),
                        ..
                    }) = self.bump()
                    else {
                        return Err(ParseError::new(
                            "expected class name after `.`",
                            self.current_offset(),
                        ));
                    };
                    simples.push(SimpleSelector::Class(name.clone()));
                }
                CssToken::Hash { value, is_id } => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "id selector cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    if !*is_id {
                        return Err(ParseError::new(
                            format!("invalid id selector `#{value}`"),
                            tok.span.offset,
                        ));
                    }
                    self.pos += 1;
                    simples.push(SimpleSelector::Id(value.clone()));
                }
                CssToken::LeftBracket => {
                    if pseudo_element.is_some() {
                        return Err(ParseError::new(
                            "attribute selector cannot follow a pseudo-element",
                            tok.span.offset,
                        ));
                    }
                    simples.push(SimpleSelector::Attribute(self.parse_attribute()?));
                }
                CssToken::Colon => {
                    self.pos += 1;
                    if matches!(
                        self.peek(),
                        Some(SpannedToken {
                            token: CssToken::Colon,
                            ..
                        })
                    ) {
                        self.pos += 1;
                        let next_pe = self.parse_pseudo_element()?;
                        attach_pseudo_element(
                            &mut pseudo_element,
                            &mut pseudo_chain_depth,
                            next_pe,
                            self.profile,
                            tok.span.offset,
                        )?;
                    } else if self.profile == SelectorProfile::FullCascade
                        && let Some(SpannedToken {
                            token: CssToken::Ident(name),
                            ..
                        }) = self.peek()
                        && let Some(next_pe) = parse_legacy_single_colon_pseudo_element(name)
                    {
                        self.pos += 1;
                        attach_pseudo_element(
                            &mut pseudo_element,
                            &mut pseudo_chain_depth,
                            next_pe,
                            self.profile,
                            tok.span.offset,
                        )?;
                    } else if let Some(ref pe) = pseudo_element {
                        let policy = if self.profile == SelectorProfile::FullCascade {
                            trailing_policy_for_pseudo_element(pe)
                        } else {
                            TrailingPseudoPolicy::None
                        };
                        if policy == TrailingPseudoPolicy::None {
                            return Err(ParseError::new(
                                "pseudo-class cannot follow a pseudo-element",
                                tok.span.offset,
                            ));
                        }
                        let prev_policy = self.trailing_policy.replace(policy);
                        let pc_res = self.parse_pseudo_class();
                        self.trailing_policy = prev_policy;
                        let pc = pc_res?;
                        if is_pseudo_allowed_after(&pc, policy) {
                            simples.push(SimpleSelector::PseudoClass(pc));
                        } else {
                            return Err(ParseError::new(
                                "pseudo-class cannot follow this pseudo-element",
                                tok.span.offset,
                            ));
                        }
                    } else {
                        simples.push(SimpleSelector::PseudoClass(self.parse_pseudo_class()?));
                    }
                }
                _ => break,
            }
        }

        if element.is_none() && simples.is_empty() && pseudo_element.is_none() {
            return Err(ParseError::new("expected a selector", start));
        }

        Ok(CompoundSelector {
            element,
            simples,
            pseudo_element,
        })
    }

    fn parse_pseudo_element(&mut self) -> Result<PseudoElement, ParseError> {
        let offset = self.current_offset();
        match self.bump() {
            Some(SpannedToken {
                token: CssToken::Ident(name),
                ..
            }) => parse_ident_pseudo_element(name, offset, self.profile, self.strict_known_pseudos),
            Some(SpannedToken {
                token: CssToken::Function(name),
                ..
            }) if self.profile == SelectorProfile::FullCascade => {
                let lower = name.to_ascii_lowercase();
                let inner = self.take_balanced_parens(offset)?;
                if lower == "slotted" {
                    if self.depth >= MAX_SELECTOR_DEPTH {
                        return Err(ParseError::new(
                            "selector nesting exceeds maximum depth",
                            offset,
                        ));
                    }
                    let mut sub = self.child_parser(inner, true, true, false);
                    sub.skip_ws();
                    let compound = sub.parse_compound()?;
                    sub.skip_ws();
                    if compound.pseudo_element.is_some() || sub.peek().is_some() {
                        return Err(ParseError::new(
                            "`::slotted(...)` requires a single compound selector without pseudo-elements",
                            offset,
                        ));
                    }
                    return Ok(PseudoElement::Slotted(Box::new(compound)));
                }
                if lower == "cue" {
                    if self.depth >= MAX_SELECTOR_DEPTH {
                        return Err(ParseError::new(
                            "selector nesting exceeds maximum depth",
                            offset,
                        ));
                    }
                    let branches = split_top_level_commas(inner);
                    if branches.is_empty() {
                        return Err(ParseError::new("empty `::cue(...)` selector list", offset));
                    }
                    for branch in branches {
                        let mut sub = self.child_parser(branch, true, true, false);
                        sub.skip_ws();
                        let compound = sub.parse_compound()?;
                        sub.skip_ws();
                        if compound.pseudo_element.is_some() || sub.peek().is_some() {
                            return Err(ParseError::new(
                                "`::cue(...)` requires compound selectors without pseudo-elements",
                                offset,
                            ));
                        }
                    }
                    return Ok(PseudoElement::Other("cue(...)".to_owned()));
                }
                if is_valid_functional_pseudo_element_args(&lower, inner) {
                    return Ok(PseudoElement::Other(format!("{lower}(...)")));
                }
                Err(ParseError::new(
                    format!("unsupported or invalid functional pseudo-element `::{lower}(…)`"),
                    offset,
                ))
            }
            _ => Err(ParseError::new(
                "expected pseudo-element name after `::`",
                offset,
            )),
        }
    }

    fn parse_pseudo_class(&mut self) -> Result<PseudoClass, ParseError> {
        let offset = self.current_offset();
        match self.bump() {
            Some(SpannedToken {
                token: CssToken::Ident(name),
                ..
            }) => parse_ident_pseudo_class(name, offset, self.profile, self.strict_known_pseudos),
            Some(SpannedToken {
                token: CssToken::Function(name),
                ..
            }) => {
                let lower = name.to_ascii_lowercase();
                let inner = self.take_balanced_parens(offset)?;
                match lower.as_str() {
                    "not" | "is" | "where" => {
                        if self.depth >= MAX_SELECTOR_DEPTH {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                offset,
                            ));
                        }
                        if self.forgiving && matches!(lower.as_str(), "is" | "where") {
                            let mut surviving = Vec::new();
                            for branch in split_top_level_commas(inner) {
                                if branch
                                    .iter()
                                    .all(|t| matches!(t.token, CssToken::Whitespace))
                                {
                                    continue;
                                }
                                let mut sub = self.child_parser(
                                    branch,
                                    self.disallow_has,
                                    self.compound_only,
                                    true,
                                );
                                match sub.parse_complex() {
                                    Ok(sel) => {
                                        sub.skip_ws();
                                        let policy_ok = self.trailing_policy.is_none_or(|p| {
                                            is_complex_allowed_after_pseudo(&sel, p)
                                        });
                                        if sub.peek().is_none()
                                            && !selector_contains_pseudo_element(&sel)
                                            && (!self.compound_only || sel.tail.is_empty())
                                            && policy_ok
                                        {
                                            surviving.push(sel);
                                        }
                                    }
                                    Err(err)
                                        if zenui_css_value_parse::decls::is_hard_resource_limit_error(
                                            &err,
                                        ) =>
                                    {
                                        return Err(err);
                                    }
                                    Err(_) => {}
                                }
                            }
                            return Ok(if lower == "is" {
                                PseudoClass::Is(surviving)
                            } else {
                                PseudoClass::Where(surviving)
                            });
                        }
                        let mut sub =
                            self.child_parser(inner, self.disallow_has, self.compound_only, true);
                        let list = sub.parse_list()?;
                        sub.skip_ws();
                        if let Some(extra) = sub.peek() {
                            return Err(ParseError::new(
                                format!("unexpected token in `:{lower}(…)`"),
                                extra.span.offset,
                            ));
                        }
                        for sel in &list.selectors {
                            if selector_contains_pseudo_element(sel) {
                                return Err(ParseError::new(
                                    format!("pseudo-elements are not allowed inside `:{lower}(…)`"),
                                    offset,
                                ));
                            }
                            if (self.profile == SelectorProfile::Restricted || self.compound_only)
                                && !sel.tail.is_empty()
                            {
                                return Err(ParseError::new(
                                    format!("`:{lower}(…)` only accepts compound selectors"),
                                    offset,
                                )
                                .with_suggestion("move combinators outside `:{not,is,where}(…)`"));
                            }
                        }
                        Ok(match lower.as_str() {
                            "not" => PseudoClass::Not(list.selectors),
                            "is" => PseudoClass::Is(list.selectors),
                            "where" => PseudoClass::Where(list.selectors),
                            _ => unreachable!(),
                        })
                    }
                    "has" => {
                        if self.disallow_has {
                            return Err(ParseError::new(
                                "nested `:has()` selectors are not allowed",
                                offset,
                            ));
                        }
                        if self.depth >= MAX_SELECTOR_DEPTH {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                offset,
                            ));
                        }
                        let mut sub = self.child_parser(inner, true, false, false);
                        let rels = sub.parse_relative_list(offset)?;
                        Ok(PseudoClass::Has(rels))
                    }
                    "nth-child" | "nth-last-child" => {
                        let is_last = lower == "nth-last-child";
                        if let Some((ab_tokens, sel_tokens)) = split_nth_of_clause(inner) {
                            if self.profile != SelectorProfile::FullCascade {
                                return Err(ParseError::new(
                                    format!(
                                        "`:{lower}(… of …)` is outside the restricted selector profile"
                                    ),
                                    offset,
                                ));
                            }
                            if self.depth >= MAX_SELECTOR_DEPTH {
                                return Err(ParseError::new(
                                    "selector nesting exceeds maximum depth",
                                    offset,
                                ));
                            }
                            let ab = parse_an_plus_b(ab_tokens, offset)?;
                            // CSS Selectors 4: `of <complex-selector-list>` 顶层非容错（`parse_list()` 严格），
                            // 同时透传 `self.forgiving` 以保留内层 `:is()` / `:where()` 在样式表中的容错语义。
                            let mut sub = self.child_parser(
                                sel_tokens,
                                self.disallow_has,
                                self.compound_only,
                                false,
                            );
                            let list = sub.parse_list()?;
                            sub.skip_ws();
                            if let Some(extra) = sub.peek() {
                                return Err(ParseError::new(
                                    format!("unexpected token in `:{lower}(… of …)`"),
                                    extra.span.offset,
                                ));
                            }
                            if list.selectors.is_empty() {
                                return Err(ParseError::new(
                                    format!("empty selector list after `of` in `:{lower}(…)`"),
                                    offset,
                                ));
                            }
                            for sel in &list.selectors {
                                if selector_contains_pseudo_element(sel) {
                                    return Err(ParseError::new(
                                        format!(
                                            "pseudo-elements are not allowed inside `:{lower}(… of …)`"
                                        ),
                                        offset,
                                    ));
                                }
                            }
                            Ok(if is_last {
                                PseudoClass::NthLastChildOf(ab, list.selectors)
                            } else {
                                PseudoClass::NthChildOf(ab, list.selectors)
                            })
                        } else {
                            let ab = parse_an_plus_b(inner, offset)?;
                            Ok(if is_last {
                                PseudoClass::NthLastChild(ab)
                            } else {
                                PseudoClass::NthChild(ab)
                            })
                        }
                    }
                    "nth-of-type" => Ok(PseudoClass::NthOfType(parse_an_plus_b(inner, offset)?)),
                    "nth-last-of-type" => {
                        Ok(PseudoClass::NthLastOfType(parse_an_plus_b(inner, offset)?))
                    }
                    "dir" => {
                        let dir =
                            parse_dir(inner, offset, self.profile == SelectorProfile::FullCascade)?;
                        Ok(PseudoClass::Dir(dir))
                    }
                    "lang" if self.profile == SelectorProfile::FullCascade => {
                        Ok(PseudoClass::Lang(parse_lang_pseudo_args(inner, offset)?))
                    }
                    "state" if self.profile == SelectorProfile::FullCascade => {
                        if !is_valid_state_pseudo_args(inner) {
                            return Err(ParseError::new(
                                "`:state(...)` requires a single custom-state identifier",
                                offset,
                            ));
                        }
                        Ok(PseudoClass::Vendor("state(...)".to_owned()))
                    }
                    "host" | "host-context" if self.profile == SelectorProfile::FullCascade => {
                        if self.depth >= MAX_SELECTOR_DEPTH {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                offset,
                            ));
                        }
                        let mut sub = self.child_parser(inner, true, true, false);
                        sub.skip_ws();
                        let compound = sub.parse_compound()?;
                        sub.skip_ws();
                        if compound.pseudo_element.is_some() || sub.peek().is_some() {
                            return Err(ParseError::new(
                                format!("`:{lower}(...)` requires a single compound selector"),
                                offset,
                            ));
                        }
                        Ok(if lower == "host" {
                            PseudoClass::HostSelector(Box::new(compound))
                        } else {
                            PseudoClass::HostContext(Box::new(compound))
                        })
                    }
                    other => Err(ParseError::new(
                        format!("unsupported functional pseudo-class `:{other}(…)`"),
                        offset,
                    )),
                }
            }
            _ => Err(ParseError::new(
                "expected pseudo-class name after `:`",
                offset,
            )),
        }
    }

    fn parse_relative_list(
        &mut self,
        has_offset: usize,
    ) -> Result<Vec<RelativeSelector>, ParseError> {
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            let comb_offset = self.current_offset();
            let leading = self.parse_combinator_delim();
            if leading == Some(Combinator::SubsequentSibling)
                && self.profile == SelectorProfile::Restricted
            {
                return Err(ParseError::new(
                    "`:has(~ …)` is outside the bounded `:has()` subset",
                    comb_offset,
                )
                .with_suggestion(
                    "use `:has(compound)`, `:has(> compound)`, or `:has(+ compound)`",
                ));
            }
            let selector = self.parse_complex()?;
            if selector_contains_pseudo_element(&selector) {
                return Err(ParseError::new(
                    "pseudo-elements are not allowed inside `:has(…)`",
                    has_offset,
                ));
            }
            if self.profile == SelectorProfile::Restricted && !selector.tail.is_empty() {
                return Err(ParseError::new(
                    "`:has(…)` only accepts a compound selector, `> compound`, or `+ compound`",
                    has_offset,
                )
                .with_suggestion("simplify the `:has()` argument to one compound selector"));
            }
            out.push(RelativeSelector { leading, selector });
            self.skip_ws();
            if matches!(
                self.peek(),
                Some(SpannedToken {
                    token: CssToken::Comma,
                    ..
                })
            ) {
                self.pos += 1;
            } else {
                break;
            }
        }
        if let Some(extra) = self.peek() {
            return Err(ParseError::new(
                "unexpected token inside `:has(…)`",
                extra.span.offset,
            ));
        }
        Ok(out)
    }

    fn take_balanced_parens(
        &mut self,
        open_offset: usize,
    ) -> Result<&'a [SpannedToken], ParseError> {
        let start = self.pos;
        let mut stack = vec![DelimKind::Paren];
        let max_delims = crate::value::MAX_VALUE_DEPTH;
        while let Some(tok) = self.peek() {
            if self.forgiving {
                // CSS Syntax Level 3 简单块消费：在容错解析模式下，函数体 `(...)` 内孤立的 `]`/`}`
                // 或嵌套 `[...]`/`{...}` 内错配的 `)` 不提前中断消费，留待内层容错/严格分支分别校验。
                match tok.token {
                    CssToken::LeftParen | CssToken::Function(_) => {
                        if stack.len() >= max_delims {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                tok.span.offset,
                            ));
                        }
                        stack.push(DelimKind::Paren);
                    }
                    CssToken::LeftBracket => {
                        if stack.len() >= max_delims {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                tok.span.offset,
                            ));
                        }
                        stack.push(DelimKind::Bracket);
                    }
                    CssToken::LeftBrace => {
                        if stack.len() >= max_delims {
                            return Err(ParseError::new(
                                "selector nesting exceeds maximum depth",
                                tok.span.offset,
                            ));
                        }
                        stack.push(DelimKind::Brace);
                    }
                    CssToken::RightParen if stack.last() == Some(&DelimKind::Paren) => {
                        stack.pop();
                    }
                    CssToken::RightBracket if stack.last() == Some(&DelimKind::Bracket) => {
                        stack.pop();
                    }
                    CssToken::RightBrace if stack.last() == Some(&DelimKind::Brace) => {
                        stack.pop();
                    }
                    _ => {}
                }
            } else {
                step_delim(&mut stack, &tok.token)
                    .map_err(|msg| ParseError::new(msg, tok.span.offset))?;
                if stack.len() > max_delims {
                    return Err(ParseError::new(
                        "selector nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
            }
            if stack.is_empty() {
                let slice = &self.tokens[start..self.pos];
                self.pos += 1;
                return Ok(slice);
            }
            self.pos += 1;
        }
        Err(ParseError::new(
            "unterminated `(` in pseudo-class",
            open_offset,
        ))
    }
}

use crate::selector_an_plus_b::{
    TrailingPseudoPolicy, attach_pseudo_element, is_complex_allowed_after_pseudo,
    is_pseudo_allowed_after, is_valid_functional_pseudo_element_args, is_valid_state_pseudo_args,
    parse_an_plus_b, parse_dir, parse_ident_pseudo_class, parse_ident_pseudo_element,
    parse_lang_pseudo_args, parse_legacy_single_colon_pseudo_element, split_nth_of_clause,
    split_top_level_commas, trailing_policy_for_pseudo_element,
};

pub(crate) fn selector_contains_pseudo_element(sel: &ComplexSelector) -> bool {
    sel.head.pseudo_element.is_some() || sel.tail.iter().any(|(_, c)| c.pseudo_element.is_some())
}

#[cfg(test)]
#[path = "selector_tests.rs"]
mod tests;
