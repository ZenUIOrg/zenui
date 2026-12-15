//! CSS Selectors 4 命名空间元素头与属性选择器解析辅助模块。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::selector::{
    AttrCaseSensitivity, AttrMatcher, AttrNamespace, AttributeSelector, ElementSelector,
    SelectorParser, SelectorProfile, ZENUI_ELEMENTS,
};

impl SelectorParser<'_> {
    /// 解析复合选择器可选的前导元素类型、通配符或命名空间前缀（`*|div`、`*|*`、`|div`、`|*`）。
    ///
    /// CSS Selectors 4 规定 `|` 两侧不允许空白；未通过 `@namespace` 声明的 `<ident>|` 前缀
    /// 恒为语法错误；[`SelectorProfile::Restricted`] 拒绝全部命名空间前缀。
    pub(crate) fn parse_leading_element_selector(
        &mut self,
    ) -> Result<Option<ElementSelector>, ParseError> {
        let Some(tok) = self.peek() else {
            return Ok(None);
        };
        let next_is_pipe = matches!(
            self.tokens.get(self.pos + 1),
            Some(SpannedToken {
                token: CssToken::Delim('|'),
                ..
            })
        );
        match &tok.token {
            CssToken::Delim('*') if next_is_pipe => {
                let offset = tok.span.offset;
                if self.profile == SelectorProfile::Restricted {
                    return Err(ParseError::new(
                        "namespace selector `*|` is not supported",
                        offset,
                    )
                    .with_suggestion(
                        "omit the namespace prefix in ZenUI's restricted selector profile",
                    ));
                }
                self.pos += 2;
                match self.bump().map(|t| &t.token) {
                    Some(CssToken::Delim('*')) => Ok(Some(ElementSelector::AnyNamespaceUniversal)),
                    Some(CssToken::Ident(tag)) => Ok(Some(ElementSelector::AnyNamespaceTag(
                        tag.to_ascii_lowercase(),
                    ))),
                    _ => Err(ParseError::new(
                        "expected type selector or `*` immediately after `*|`",
                        self.current_offset(),
                    )),
                }
            }
            CssToken::Delim('*') => {
                self.pos += 1;
                Ok(Some(ElementSelector::Universal))
            }
            CssToken::Delim('|') => {
                let offset = tok.span.offset;
                if self.profile == SelectorProfile::Restricted {
                    return Err(
                        ParseError::new("namespace selector `|` is not supported", offset)
                            .with_suggestion(
                                "omit the namespace prefix in ZenUI's restricted selector profile",
                            ),
                    );
                }
                self.pos += 1;
                match self.bump().map(|t| &t.token) {
                    Some(CssToken::Delim('*')) => Ok(Some(ElementSelector::NoNamespaceUniversal)),
                    Some(CssToken::Ident(tag)) => Ok(Some(ElementSelector::NoNamespaceTag(
                        tag.to_ascii_lowercase(),
                    ))),
                    _ => Err(ParseError::new(
                        "expected type selector or `*` immediately after `|`",
                        self.current_offset(),
                    )),
                }
            }
            CssToken::Ident(tag) if next_is_pipe => Err(ParseError::new(
                format!("undeclared namespace prefix `{tag}|`"),
                tok.span.offset,
            )),
            CssToken::Ident(tag) => {
                let lower = tag.to_ascii_lowercase();
                if self.profile == SelectorProfile::Restricted
                    && !ZENUI_ELEMENTS.contains(&lower.as_str())
                {
                    return Err(ParseError::new(
                        format!("unsupported element selector `{tag}`"),
                        tok.span.offset,
                    )
                    .with_suggestion(
                        "use a ZenUI intrinsic (`view`, `text`, `button`, `checkbox`, \
                         `text-input`, `icon`, `image`, `overlay`, `form`) or a class/data selector",
                    ));
                }
                self.pos += 1;
                Ok(Some(ElementSelector::Tag(lower)))
            }
            _ => Ok(None),
        }
    }

    /// 解析属性选择器 `[ns? name (op value flag?)?]`。
    ///
    /// 在 [`SelectorProfile::FullCascade`] 下接受 `[*|attr]` 与 `[|attr]`（`|` 两侧不可有空白），
    /// 拒绝未声明的 `[prefix|attr]`，同时保留 `[lang|=en]` 的 `|=` 连字符前缀匹配符识别。
    pub(crate) fn parse_attribute(&mut self) -> Result<AttributeSelector, ParseError> {
        let start = self.current_offset();
        self.pos += 1; // `[`
        self.skip_ws();
        let namespace = self.parse_attribute_namespace()?;
        let Some(SpannedToken {
            token: CssToken::Ident(name),
            ..
        }) = self.bump()
        else {
            let msg = if namespace == AttrNamespace::Default {
                "expected attribute name after `[`"
            } else {
                "expected attribute name immediately after namespace prefix"
            };
            return Err(ParseError::new(msg, self.current_offset()));
        };
        let name = name.clone();
        self.skip_ws();
        if matches!(
            self.peek(),
            Some(SpannedToken {
                token: CssToken::RightBracket,
                ..
            })
        ) {
            self.pos += 1;
            return Ok(AttributeSelector {
                namespace,
                name,
                matcher: None,
                case_sensitivity: AttrCaseSensitivity::Default,
            });
        }
        let op_offset = self.current_offset();
        let op = match self.bump().map(|t| &t.token) {
            Some(CssToken::Delim('=')) => "=",
            Some(CssToken::Delim(c @ ('~' | '^' | '$' | '*'))) => {
                if !matches!(self.bump().map(|t| &t.token), Some(CssToken::Delim('='))) {
                    return Err(ParseError::new(
                        format!("expected `=` after `{c}` in attribute selector"),
                        op_offset,
                    ));
                }
                match c {
                    '~' => "~=",
                    '^' => "^=",
                    '$' => "$=",
                    '*' => "*=",
                    _ => unreachable!(),
                }
            }
            Some(CssToken::Delim('|')) => {
                if self.profile == SelectorProfile::Restricted {
                    return Err(ParseError::new(
                        "attribute matcher `|=` is not supported",
                        op_offset,
                    )
                    .with_suggestion("use exact `=` or prefix `^=` matching"));
                }
                if !matches!(self.bump().map(|t| &t.token), Some(CssToken::Delim('='))) {
                    return Err(ParseError::new(
                        "expected `=` after `|` in attribute selector",
                        op_offset,
                    ));
                }
                "|="
            }
            _ => {
                return Err(ParseError::new(
                    "expected attribute matcher (`=`, `~=`, `^=`, `$=`, `*=`) or `]`",
                    op_offset,
                ));
            }
        };
        self.skip_ws();
        let val = match self.bump().map(|t| &t.token) {
            Some(CssToken::String(s) | CssToken::Ident(s)) => s.clone(),
            _ => {
                return Err(ParseError::new(
                    "expected attribute value string or identifier",
                    self.current_offset(),
                ));
            }
        };
        self.skip_ws();
        let mut case_sensitivity = AttrCaseSensitivity::Default;
        if let Some(SpannedToken {
            token: CssToken::Ident(flag),
            span,
        }) = self.peek()
        {
            if flag.eq_ignore_ascii_case("i") {
                case_sensitivity = AttrCaseSensitivity::Insensitive;
                self.pos += 1;
            } else if flag.eq_ignore_ascii_case("s") {
                case_sensitivity = AttrCaseSensitivity::Sensitive;
                self.pos += 1;
            } else {
                return Err(ParseError::new(
                    format!("unknown attribute selector flag `{flag}`"),
                    span.offset,
                ));
            }
            self.skip_ws();
        }
        if !matches!(self.bump().map(|t| &t.token), Some(CssToken::RightBracket)) {
            return Err(ParseError::new(
                "unterminated attribute selector: expected `]`",
                start,
            ));
        }
        let matcher = Some(match op {
            "=" => AttrMatcher::Exact(val),
            "~=" => AttrMatcher::Includes(val),
            "^=" => AttrMatcher::Prefix(val),
            "$=" => AttrMatcher::Suffix(val),
            "*=" => AttrMatcher::Substring(val),
            "|=" => AttrMatcher::DashMatch(val),
            _ => unreachable!(),
        });
        Ok(AttributeSelector {
            namespace,
            name,
            matcher,
            case_sensitivity,
        })
    }

    fn parse_attribute_namespace(&mut self) -> Result<AttrNamespace, ParseError> {
        let Some(tok) = self.peek() else {
            return Ok(AttrNamespace::Default);
        };
        let next_is_pipe = matches!(
            self.tokens.get(self.pos + 1),
            Some(SpannedToken {
                token: CssToken::Delim('|'),
                ..
            })
        );
        match &tok.token {
            CssToken::Delim('*') if next_is_pipe => {
                if self.profile == SelectorProfile::Restricted {
                    return Err(ParseError::new(
                        "attribute namespace prefix `*|` is not supported",
                        tok.span.offset,
                    )
                    .with_suggestion(
                        "omit the namespace prefix in ZenUI's restricted selector profile",
                    ));
                }
                self.pos += 2;
                Ok(AttrNamespace::Any)
            }
            CssToken::Delim('|') => {
                if self.profile == SelectorProfile::Restricted {
                    return Err(ParseError::new(
                        "attribute namespace prefix `|` is not supported",
                        tok.span.offset,
                    )
                    .with_suggestion(
                        "omit the namespace prefix in ZenUI's restricted selector profile",
                    ));
                }
                self.pos += 1;
                Ok(AttrNamespace::None)
            }
            CssToken::Ident(prefix) if next_is_pipe => {
                // 紧接 `=` 时是 `[lang|=en]` 的 `|=` 连字符匹配符，而非属性命名空间前缀。
                let after_pipe_is_eq = matches!(
                    self.tokens.get(self.pos + 2),
                    Some(SpannedToken {
                        token: CssToken::Delim('='),
                        ..
                    })
                );
                if after_pipe_is_eq {
                    Ok(AttrNamespace::Default)
                } else {
                    Err(ParseError::new(
                        format!("undeclared attribute namespace prefix `{prefix}|`"),
                        tok.span.offset,
                    ))
                }
            }
            _ => Ok(AttrNamespace::Default),
        }
    }
}
