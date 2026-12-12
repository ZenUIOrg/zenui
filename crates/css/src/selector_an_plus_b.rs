//! 选择器内的微语法辅助解析（`:dir(...)`、`:nth-*(An+B)` 与顶层逗号切分）。

use std::collections::HashSet;

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::selector::{
    AnPlusB, ComplexSelector, PseudoClass, PseudoElement, SelectorProfile, SimpleSelector,
    Specificity, TextDirection,
};

impl PseudoClass {
    /// 伪类的特异性。
    pub fn specificity(&self) -> Specificity {
        match self {
            Self::Where(_) => Specificity::ZERO,
            Self::Not(list) | Self::Is(list) => list
                .iter()
                .map(ComplexSelector::specificity)
                .max()
                .unwrap_or(Specificity::ZERO),
            Self::NthChildOf(_, list) | Self::NthLastChildOf(_, list) => {
                Specificity::CLASS
                    + list
                        .iter()
                        .map(ComplexSelector::specificity)
                        .max()
                        .unwrap_or(Specificity::ZERO)
            }
            Self::Has(list) => list
                .iter()
                .map(|rel| rel.selector.specificity())
                .max()
                .unwrap_or(Specificity::ZERO),
            Self::HostSelector(inner) | Self::HostContext(inner) => {
                Specificity::CLASS + inner.specificity()
            }
            _ => Specificity::CLASS,
        }
    }
}

impl PseudoElement {
    /// 伪元素（含 `::slotted(...)` 参数与级联伪元素链）的特异性。
    pub fn specificity(&self) -> Specificity {
        match self {
            Self::Before | Self::After | Self::Placeholder | Self::Selection | Self::Other(_) => {
                Specificity::ELEMENT
            }
            Self::Slotted(inner) => Specificity::ELEMENT + inner.specificity(),
            Self::Chained(first, second) => first.specificity() + second.specificity(),
        }
    }

    pub(crate) fn collect_class_hooks_into(
        &self,
        out: &mut Vec<String>,
        seen: &mut HashSet<String>,
    ) {
        match self {
            Self::Slotted(inner) => inner.collect_class_hooks_into(out, seen),
            Self::Chained(first, second) => {
                first.collect_class_hooks_into(out, seen);
                second.collect_class_hooks_into(out, seen);
            }
            Self::Before | Self::After | Self::Placeholder | Self::Selection | Self::Other(_) => {}
        }
    }
}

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
            | "-webkit-calendar-picker-indicator"
            | "-webkit-date-and-time-value"
            | "-webkit-datetime-edit"
            | "-webkit-datetime-edit-fields-wrapper"
            | "-webkit-datetime-edit-year-field"
            | "-webkit-datetime-edit-month-field"
            | "-webkit-datetime-edit-day-field"
            | "-webkit-datetime-edit-hour-field"
            | "-webkit-datetime-edit-minute-field"
            | "-webkit-datetime-edit-second-field"
            | "-webkit-datetime-edit-millisecond-field"
            | "-webkit-datetime-edit-meridiem-field"
            | "-webkit-inner-spin-button"
            | "-webkit-outer-spin-button"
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
        | "view-transition-new"
        | "scroll-button" => {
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

/// 伪元素后允许尾随伪类的策略分级。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrailingPseudoPolicy {
    /// 不允许任何尾随伪类（如 `::before`、`::after`、`::marker`、`::slotted(...)`）。
    None,
    /// 仅允许用户交互伪类与仅含这些伪类的逻辑组合（`::file-selector-button`）。
    UserActionOnly,
    /// 元素背书伪元素（`::part(...)`、`::details-content`）：允许元素状态伪类及仅含合法单复合状态伪类的逻辑组合，
    /// 拒绝树结构伪类、`:inert`、`:has()`、标签/类/ID/属性与组合符。
    PartLike,
}

pub(crate) fn trailing_policy_for_pseudo_element(pe: &PseudoElement) -> TrailingPseudoPolicy {
    match pe {
        PseudoElement::Chained(_, second) => trailing_policy_for_pseudo_element(second),
        PseudoElement::Other(name) if name == "file-selector-button" => {
            TrailingPseudoPolicy::UserActionOnly
        }
        PseudoElement::Other(name) if name.starts_with("part(") || name == "details-content" => {
            TrailingPseudoPolicy::PartLike
        }
        _ => TrailingPseudoPolicy::None,
    }
}

fn is_scoping_pseudo_element(pe: &PseudoElement) -> bool {
    matches!(pe, PseudoElement::Slotted(_))
        || matches!(pe, PseudoElement::Other(name) if name.starts_with("part("))
}

fn is_element_backed_chain_head(pe: &PseudoElement) -> bool {
    matches!(
        pe,
        PseudoElement::Other(name)
            if name == "details-content"
                || name.starts_with("part(")
                || name.starts_with("picker(")
    )
}

fn is_slotted_chainable_target(pe: &PseudoElement) -> bool {
    matches!(
        pe,
        PseudoElement::Before | PseudoElement::After | PseudoElement::Placeholder
    ) || matches!(
        pe,
        PseudoElement::Other(name)
            if matches!(
                name.as_str(),
                "marker"
                    | "file-selector-button"
                    | "backdrop"
                    | "details-content"
                    | "view-transition"
                    | "scroll-marker"
                    | "scroll-marker-group"
                    | "column"
                    | "checkmark"
                    | "picker-icon"
            ) || name.starts_with("view-transition-")
                || name.starts_with("picker(")
                || name.starts_with("scroll-button(")
    )
}

pub(crate) fn can_chain_pseudo_element(first: &PseudoElement, second: &PseudoElement) -> bool {
    match first {
        PseudoElement::Chained(_, tail) => can_chain_pseudo_element(tail, second),
        f if is_element_backed_chain_head(f) => !is_scoping_pseudo_element(second),
        PseudoElement::Slotted(_) => is_slotted_chainable_target(second),
        PseudoElement::Before | PseudoElement::After => {
            matches!(second, PseudoElement::Other(name) if name == "marker")
        }
        _ => false,
    }
}

pub(crate) fn is_complex_allowed_after_pseudo(
    sel: &ComplexSelector,
    policy: TrailingPseudoPolicy,
) -> bool {
    if !sel.tail.is_empty()
        || sel.head.element.is_some()
        || sel.head.pseudo_element.is_some()
        || sel.head.simples.is_empty()
    {
        return false;
    }
    sel.head.simples.iter().all(|simple| match simple {
        SimpleSelector::PseudoClass(pc) => is_pseudo_allowed_after(pc, policy),
        _ => false,
    })
}

pub(crate) fn is_pseudo_allowed_after(pc: &PseudoClass, policy: TrailingPseudoPolicy) -> bool {
    match policy {
        TrailingPseudoPolicy::None => false,
        TrailingPseudoPolicy::UserActionOnly => match pc {
            PseudoClass::Hover
            | PseudoClass::Active
            | PseudoClass::Focus
            | PseudoClass::FocusVisible
            | PseudoClass::FocusWithin => true,
            PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) => list
                .iter()
                .all(|c| is_complex_allowed_after_pseudo(c, policy)),
            _ => false,
        },
        TrailingPseudoPolicy::PartLike => match pc {
            PseudoClass::Hover
            | PseudoClass::Active
            | PseudoClass::Focus
            | PseudoClass::FocusVisible
            | PseudoClass::FocusWithin
            | PseudoClass::Disabled
            | PseudoClass::Enabled
            | PseudoClass::Checked
            | PseudoClass::Indeterminate
            | PseudoClass::PlaceholderShown
            | PseudoClass::Autofill
            | PseudoClass::Optional
            | PseudoClass::Required
            | PseudoClass::Valid
            | PseudoClass::Invalid
            | PseudoClass::UserValid
            | PseudoClass::UserInvalid
            | PseudoClass::InRange
            | PseudoClass::OutOfRange
            | PseudoClass::ReadOnly
            | PseudoClass::Target
            | PseudoClass::Visited
            | PseudoClass::Open
            | PseudoClass::PopoverOpen
            | PseudoClass::Default
            | PseudoClass::Dir(_) => true,
            PseudoClass::Vendor(name) => name == "lang" || is_known_vendor_pseudo_class(name),
            PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) => list
                .iter()
                .all(|c| is_complex_allowed_after_pseudo(c, policy)),
            _ => false,
        },
    }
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
            // 样式表模式下仅额外容忍遗留 `::-webkit-*` 伪元素（与 Chrome 兼容并覆盖 Tailwind preflight）；
            // 未知普通伪元素（如 `::bogus`）及未知 `::-moz-*` 在所有模式下均拒绝。
            let allowed = profile == SelectorProfile::FullCascade
                && (is_known_full_cascade_pseudo_element(other)
                    || (!strict_known_pseudos && other.starts_with("-webkit-")));
            if allowed {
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
    _strict_known_pseudos: bool,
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
                && is_known_vendor_pseudo_class(other) =>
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

    let parse_saturating_i32 = |raw: &str| -> Option<i32> {
        let (neg, digits) = if let Some(rest) = raw.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = raw.strip_prefix('+') {
            (false, rest)
        } else {
            (false, raw)
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut acc: i64 = 0;
        let limit: i64 = if neg {
            -(i64::from(i32::MIN))
        } else {
            i64::from(i32::MAX)
        };
        for b in digits.bytes() {
            acc = acc.saturating_mul(10).saturating_add(i64::from(b - b'0'));
            if acc >= limit {
                return Some(if neg { i32::MIN } else { i32::MAX });
            }
        }
        Some(if neg { -(acc as i32) } else { acc as i32 })
    };
    let parse_int_raw = |raw: &str| -> Option<i32> {
        if raw.contains(['.', 'e', 'E']) {
            return None;
        }
        parse_saturating_i32(raw)
    };
    let parse_signed_int = |tok: &CssToken| -> Option<i32> {
        match tok {
            CssToken::Number {
                raw, is_int: true, ..
            } if raw.starts_with(['+', '-']) => parse_saturating_i32(raw),
            _ => None,
        }
    };
    let parse_signless_int = |tok: &CssToken| -> Option<i32> {
        match tok {
            CssToken::Number {
                raw, is_int: true, ..
            } if !raw.starts_with(['+', '-']) => parse_saturating_i32(raw),
            _ => None,
        }
    };
    let parse_signless_neg = |tok: &CssToken| -> Option<i32> {
        match tok {
            CssToken::Number {
                raw, is_int: true, ..
            } if !raw.starts_with(['+', '-']) => parse_saturating_i32(&format!("-{raw}")),
            _ => None,
        }
    };
    let parse_ndashdigit = |digits: &str| -> Result<i32, ParseError> {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ParseError::new("invalid `An+B` offset digits", offset));
        }
        parse_saturating_i32(&format!("-{digits}"))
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
            [CssToken::Delim('-'), tok] => parse_signless_neg(tok)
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
            [tok] => parse_signless_neg(tok)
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
                let b = parse_saturating_i32(raw)
                    .ok_or_else(|| ParseError::new("`An+B` integer out of range", offset))?;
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
