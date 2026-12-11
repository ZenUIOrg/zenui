//! 选择器内的微语法辅助解析（`:dir(...)`、`:nth-*(An+B)` 与顶层逗号切分）。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::selector::{AnPlusB, PseudoClass, PseudoElement, SelectorProfile, TextDirection};

pub(crate) fn parse_dir(
    tokens: &[SpannedToken],
    offset: usize,
    full_cascade: bool,
) -> Result<TextDirection, ParseError> {
    let non_ws: Vec<&CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    match non_ws.as_slice() {
        [CssToken::Ident(dir)] if dir.eq_ignore_ascii_case("ltr") => Ok(TextDirection::Ltr),
        [CssToken::Ident(dir)] if dir.eq_ignore_ascii_case("rtl") => Ok(TextDirection::Rtl),
        [CssToken::Ident(_)] if full_cascade => Ok(TextDirection::Other),
        _ => Err(ParseError::new("`:dir(…)` expects `ltr` or `rtl`", offset)),
    }
}

/// 在 `:nth-child(...)` / `:nth-last-child(...)` 记号流中查找顶层 `of` 关键字，
/// 返回 `Some((an_plus_b_tokens, selector_list_tokens))`；不含顶层 `of` 时返回 `None`。
pub(crate) fn split_nth_of_clause(
    tokens: &[SpannedToken],
) -> Option<(&[SpannedToken], &[SpannedToken])> {
    let mut depth = 0usize;
    for (i, tok) in tokens.iter().enumerate() {
        match &tok.token {
            CssToken::Function(_)
            | CssToken::LeftParen
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Ident(s) if depth == 0 && s.eq_ignore_ascii_case("of") => {
                return Some((&tokens[..i], &tokens[i + 1..]));
            }
            _ => {}
        }
    }
    None
}

/// 供 `@supports selector(...)` 严格模式识别已知 CSS 伪元素（过滤 `::bogus`）。
pub(crate) fn is_known_full_cascade_pseudo_element(lower: &str) -> bool {
    matches!(
        lower,
        "first-line"
            | "first-letter"
            | "marker"
            | "backdrop"
            | "file-selector-button"
            | "cue"
            | "cue-region"
            | "target-text"
            | "spelling-error"
            | "grammar-error"
            | "details-content"
            | "checkmark"
            | "picker-icon"
            | "view-transition"
            | "scroll-marker"
            | "scroll-marker-group"
            | "column"
            | "search-text"
            | "-webkit-details-marker"
            | "-webkit-file-upload-button"
            | "-webkit-input-placeholder"
            | "-webkit-search-cancel-button"
            | "-webkit-search-decoration"
            | "-webkit-slider-thumb"
            | "-webkit-slider-runnable-track"
            | "-webkit-scrollbar"
            | "-webkit-scrollbar-thumb"
            | "-webkit-scrollbar-track"
            | "-moz-placeholder"
            | "-moz-focus-inner"
            | "-moz-range-thumb"
            | "-moz-range-track"
    )
}

/// 供 `@supports selector(...)` 严格模式识别已知厂商前缀伪类（过滤 `:-webkit-bogus`）。
pub(crate) fn is_known_vendor_pseudo_class(lower: &str) -> bool {
    matches!(
        lower,
        "-moz-focusring"
            | "-moz-ui-invalid"
            | "-moz-ui-valid"
            | "-moz-placeholder"
            | "-moz-read-only"
            | "-moz-read-write"
            | "-webkit-autofill"
            | "-webkit-full-screen"
            | "-webkit-any-link"
    )
}

/// 校验 CSS Selectors 4 函数式伪元素（如 `::part(a b)`、`::highlight(x)`、`::picker(select)`、
/// `::view-transition-*(...)`）的内部参数记号流（`::slotted(...)` 由上层选择器解析器校验复合选择器）。
pub(crate) fn is_valid_functional_pseudo_element_args(lower: &str, inner: &[SpannedToken]) -> bool {
    let non_ws: Vec<&CssToken> = inner
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    if non_ws.is_empty() {
        return false;
    }
    match lower {
        "part" => non_ws.iter().all(|t| matches!(t, CssToken::Ident(_))),
        "highlight" | "picker" => non_ws.len() == 1 && matches!(non_ws[0], CssToken::Ident(_)),
        "view-transition-group"
        | "view-transition-image-pair"
        | "view-transition-old"
        | "view-transition-new" => {
            non_ws.len() == 1 && matches!(non_ws[0], CssToken::Ident(_) | CssToken::Delim('*'))
        }
        _ => false,
    }
}

/// 校验 CSS Selectors 4 `:lang(<ident-or-string>#)` 内部参数记号流。
pub(crate) fn is_valid_lang_pseudo_args(inner: &[SpannedToken]) -> bool {
    let parts = split_top_level_commas(inner);
    !parts.is_empty()
        && parts.into_iter().all(|part| {
            let non_ws: Vec<&CssToken> = part
                .iter()
                .map(|t| &t.token)
                .filter(|t| !matches!(t, CssToken::Whitespace))
                .collect();
            non_ws.len() == 1 && matches!(non_ws[0], CssToken::Ident(_) | CssToken::String(_))
        })
}

pub(crate) fn is_allowed_after_pseudo_element(pc: &PseudoClass) -> bool {
    matches!(
        pc,
        PseudoClass::Hover
            | PseudoClass::Active
            | PseudoClass::Focus
            | PseudoClass::FocusVisible
            | PseudoClass::FocusWithin
            | PseudoClass::Disabled
            | PseudoClass::Enabled
            | PseudoClass::Is(_)
            | PseudoClass::Where(_)
            | PseudoClass::Not(_)
    )
}

pub(crate) fn parse_ident_pseudo_element(
    name: &str,
    offset: usize,
    profile: SelectorProfile,
    strict_known_pseudos: bool,
) -> Result<PseudoElement, ParseError> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "before" => Ok(PseudoElement::Before),
        "after" => Ok(PseudoElement::After),
        "placeholder" => Ok(PseudoElement::Placeholder),
        "selection" => Ok(PseudoElement::Selection),
        other => {
            if profile == SelectorProfile::FullCascade
                && (!strict_known_pseudos || is_known_full_cascade_pseudo_element(other))
            {
                Ok(PseudoElement::Other(other.to_owned()))
            } else {
                Err(
                    ParseError::new(format!("unsupported pseudo-element `::{other}`"), offset)
                        .with_suggestion(
                            "v1 pseudo-elements are `::before`, `::after`, `::placeholder`, and `::selection`",
                        ),
                )
            }
        }
    }
}

pub(crate) fn parse_ident_pseudo_class(
    name: &str,
    offset: usize,
    profile: SelectorProfile,
    strict_known_pseudos: bool,
) -> Result<PseudoClass, ParseError> {
    match name.to_ascii_lowercase().as_str() {
        "hover" => Ok(PseudoClass::Hover),
        "focus" => Ok(PseudoClass::Focus),
        "focus-visible" => Ok(PseudoClass::FocusVisible),
        "focus-within" => Ok(PseudoClass::FocusWithin),
        "active" => Ok(PseudoClass::Active),
        "disabled" => Ok(PseudoClass::Disabled),
        "enabled" => Ok(PseudoClass::Enabled),
        "checked" => Ok(PseudoClass::Checked),
        "indeterminate" => Ok(PseudoClass::Indeterminate),
        "placeholder-shown" => Ok(PseudoClass::PlaceholderShown),
        "autofill" => Ok(PseudoClass::Autofill),
        "optional" => Ok(PseudoClass::Optional),
        "required" => Ok(PseudoClass::Required),
        "valid" => Ok(PseudoClass::Valid),
        "invalid" => Ok(PseudoClass::Invalid),
        "user-valid" => Ok(PseudoClass::UserValid),
        "user-invalid" => Ok(PseudoClass::UserInvalid),
        "in-range" => Ok(PseudoClass::InRange),
        "out-of-range" => Ok(PseudoClass::OutOfRange),
        "read-only" => Ok(PseudoClass::ReadOnly),
        "empty" => Ok(PseudoClass::Empty),
        "target" => Ok(PseudoClass::Target),
        "visited" => Ok(PseudoClass::Visited),
        "inert" => Ok(PseudoClass::Inert),
        "open" => Ok(PseudoClass::Open),
        "popover-open" if profile == SelectorProfile::FullCascade => Ok(PseudoClass::PopoverOpen),
        "default" => Ok(PseudoClass::Default),
        "scope" => Ok(PseudoClass::Scope),
        "root" => Ok(PseudoClass::Root),
        "host" => Ok(PseudoClass::Host),
        "first-child" => Ok(PseudoClass::FirstChild),
        "last-child" => Ok(PseudoClass::LastChild),
        "only-child" => Ok(PseudoClass::OnlyChild),
        "first-of-type" => Ok(PseudoClass::FirstOfType),
        "last-of-type" => Ok(PseudoClass::LastOfType),
        "only-of-type" => Ok(PseudoClass::OnlyOfType),
        other
            if profile == SelectorProfile::FullCascade
                && (other.starts_with("-moz-") || other.starts_with("-webkit-"))
                && (!strict_known_pseudos || is_known_vendor_pseudo_class(other)) =>
        {
            Ok(PseudoClass::Vendor(other.to_owned()))
        }
        other => Err(ParseError::new(
            format!("unsupported pseudo-class `:{other}`"),
            offset,
        )),
    }
}

pub(crate) fn parse_an_plus_b(
    tokens: &[SpannedToken],
    offset: usize,
) -> Result<AnPlusB, ParseError> {
    // 按 CSS Syntax Level 3 `An+B` 词法产生式逐 token 匹配，避免拼接相邻数字/标识符或接受
    // 注释拆开的负号（如 `n-1 2`、`2n-1 2`、`2/*c*/n`、`-/*c*/3`、`-/*c*/n`）。
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    let slice = &tokens[start..end];
    if slice.is_empty() {
        return Err(ParseError::new("empty `An+B` expression", offset));
    }

    let parse_int_raw = |raw: &str| -> Option<i32> {
        if raw.contains(['.', 'e', 'E']) {
            return None;
        }
        raw.parse::<i32>().ok()
    };
    let parse_signed_int = |tok: &CssToken| -> Option<i32> {
        match tok {
            CssToken::Number {
                raw, is_int: true, ..
            } if raw.starts_with(['+', '-']) => raw.parse::<i32>().ok(),
            _ => None,
        }
    };
    let parse_signless_int = |tok: &CssToken| -> Option<i32> {
        match tok {
            CssToken::Number {
                raw, is_int: true, ..
            } if !raw.starts_with(['+', '-']) => raw.parse::<i32>().ok(),
            _ => None,
        }
    };
    let parse_ndashdigit = |digits: &str| -> Result<i32, ParseError> {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ParseError::new("invalid `An+B` offset digits", offset));
        }
        digits
            .parse::<i32>()
            .ok()
            .and_then(i32::checked_neg)
            .ok_or_else(|| ParseError::new("`An+B` offset out of range", offset))
    };
    let parse_tail_b = |rest: &[SpannedToken]| -> Result<i32, ParseError> {
        let non_ws: Vec<&CssToken> = rest
            .iter()
            .map(|t| &t.token)
            .filter(|t| !matches!(t, CssToken::Whitespace))
            .collect();
        match non_ws.as_slice() {
            [] => Ok(0),
            [tok] => parse_signed_int(tok)
                .ok_or_else(|| ParseError::new("invalid signed offset in `An+B`", offset)),
            [CssToken::Delim('+'), tok] => parse_signless_int(tok)
                .ok_or_else(|| ParseError::new("expected signless integer after `+`", offset)),
            [CssToken::Delim('-'), tok] => parse_signless_int(tok)
                .and_then(i32::checked_neg)
                .ok_or_else(|| ParseError::new("expected signless integer after `-`", offset)),
            _ => Err(ParseError::new("invalid trailing tokens in `An+B`", offset)),
        }
    };
    let parse_ndash_tail = |rest: &[SpannedToken]| -> Result<i32, ParseError> {
        let non_ws: Vec<&CssToken> = rest
            .iter()
            .map(|t| &t.token)
            .filter(|t| !matches!(t, CssToken::Whitespace))
            .collect();
        match non_ws.as_slice() {
            [tok] => parse_signless_int(tok)
                .and_then(i32::checked_neg)
                .ok_or_else(|| ParseError::new("expected signless integer after `n-`", offset)),
            _ => Err(ParseError::new(
                "expected signless integer after `n-`",
                offset,
            )),
        }
    };

    if slice.len() == 1 {
        match &slice[0].token {
            CssToken::Ident(s) if s.eq_ignore_ascii_case("odd") => {
                return Ok(AnPlusB { a: 2, b: 1 });
            }
            CssToken::Ident(s) if s.eq_ignore_ascii_case("even") => {
                return Ok(AnPlusB { a: 2, b: 0 });
            }
            CssToken::Number {
                raw, is_int: true, ..
            } => {
                let b = raw
                    .parse::<i32>()
                    .map_err(|_| ParseError::new("`An+B` integer out of range", offset))?;
                return Ok(AnPlusB { a: 0, b });
            }
            _ => {}
        }
    }

    match &slice[0].token {
        CssToken::Dimension { raw, unit, .. } => {
            let a = parse_int_raw(raw)
                .ok_or_else(|| ParseError::new("`An+B` coefficient must be an integer", offset))?;
            let u = unit.to_ascii_lowercase();
            let rest = &slice[1..];
            if u == "n" {
                return Ok(AnPlusB {
                    a,
                    b: parse_tail_b(rest)?,
                });
            }
            if u == "n-" {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndash_tail(rest)?,
                });
            }
            if let Some(digits) = u.strip_prefix("n-")
                && rest.is_empty()
            {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndashdigit(digits)?,
                });
            }
            Err(ParseError::new("invalid `An+B` dimension syntax", offset))
        }
        CssToken::Delim('+') => {
            // `+` 后不得隔空白，只允许紧接无前导负号的 `n` / `n-` / `n-<digits>` 标识符。
            let Some(SpannedToken {
                token: CssToken::Ident(s),
                ..
            }) = slice.get(1)
            else {
                return Err(ParseError::new("invalid `+` prefix in `An+B`", offset));
            };
            let lower = s.to_ascii_lowercase();
            let rest = &slice[2..];
            if lower == "n" {
                return Ok(AnPlusB {
                    a: 1,
                    b: parse_tail_b(rest)?,
                });
            }
            if lower == "n-" {
                return Ok(AnPlusB {
                    a: 1,
                    b: parse_ndash_tail(rest)?,
                });
            }
            if let Some(digits) = lower.strip_prefix("n-")
                && rest.is_empty()
            {
                return Ok(AnPlusB {
                    a: 1,
                    b: parse_ndashdigit(digits)?,
                });
            }
            Err(ParseError::new("invalid `+n` syntax in `An+B`", offset))
        }
        CssToken::Ident(s) => {
            let lower = s.to_ascii_lowercase();
            let (a, body) = if let Some(stripped) = lower.strip_prefix('-') {
                (-1, stripped)
            } else {
                (1, lower.as_str())
            };
            let rest = &slice[1..];
            if body == "n" {
                return Ok(AnPlusB {
                    a,
                    b: parse_tail_b(rest)?,
                });
            }
            if body == "n-" {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndash_tail(rest)?,
                });
            }
            if let Some(digits) = body.strip_prefix("n-")
                && rest.is_empty()
            {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndashdigit(digits)?,
                });
            }
            Err(ParseError::new(
                format!("invalid `An+B` expression `{s}`"),
                offset,
            ))
        }
        _ => Err(ParseError::new(
            "invalid `An+B` syntax in `:nth-*()`",
            offset,
        )),
    }
}

pub(crate) fn split_top_level_commas(tokens: &[SpannedToken]) -> Vec<&[SpannedToken]> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    for (i, tok) in tokens.iter().enumerate() {
        match tok.token {
            CssToken::Function(_)
            | CssToken::LeftParen
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Comma if depth == 0 => {
                parts.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}
