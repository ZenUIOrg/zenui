//! 选择器内的微语法辅助解析（`:dir(...)`、`:nth-*(An+B)` 与顶层逗号切分）。

use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken};
use crate::selector::{
    AnPlusB, ComplexSelector, MAX_SELECTOR_DEPTH, PseudoClass, PseudoElement, SelectorProfile,
    SimpleSelector, Specificity, TextDirection,
};

impl SimpleSelector {
    /// 简单选择器的特异性。
    pub fn specificity(&self) -> Specificity {
        match self {
            Self::Nesting => Specificity::ZERO,
            Self::Id(_) => Specificity::ID,
            Self::Class(_) | Self::Attribute(_) => Specificity::CLASS,
            Self::PseudoClass(pseudo) => pseudo.specificity(),
        }
    }
}

impl AnPlusB {
    /// 判断 1-based 序号 `index` 是否命中 `An + B`（要求 `n >= 0`）。
    pub const fn matches(self, index: usize) -> bool {
        if index == 0 || index > i32::MAX as usize {
            return false;
        }
        let idx = index as i64;
        let a = self.a as i64;
        let b = self.b as i64;
        if a == 0 {
            return idx == b;
        }
        let diff = idx - b;
        if diff % a != 0 {
            return false;
        }
        diff / a >= 0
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
    let mut stack: Vec<DelimKind> = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        match &tok.token {
            CssToken::Function(_) | CssToken::LeftParen => stack.push(DelimKind::Paren),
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
            CssToken::Ident(s) if stack.is_empty() && s.eq_ignore_ascii_case("of") => {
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
            | "target-text"
            | "spelling-error"
            | "grammar-error"
            | "details-content"
            | "checkmark"
            | "picker-icon"
            | "interest-button"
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

/// 供 `FullCascade` 模式识别仅用于标准选择器/伪元素尾随状态校验的媒体/轨道/窗口运行时无参伪类。
pub(crate) fn is_known_full_cascade_ident_pseudo_class(lower: &str) -> bool {
    matches!(
        lower,
        "target-current" | "current" | "window-inactive" | "past" | "future" | "playing" | "paused"
    )
}

/// 校验 CSS View Transitions Level 2 `<pt-name-and-class-selector>` 参数记号流：
/// `(* | <ident>)[.<ident>]*` 或 `[.<ident>]+`（组件之间不允许空白）。
fn is_valid_view_transition_arg(inner: &[SpannedToken]) -> bool {
    let start = inner
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(inner.len());
    let end = inner
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    let slice = &inner[start..end];
    if slice.is_empty() {
        return false;
    }
    let mut i = 0;
    let has_name = matches!(slice[0].token, CssToken::Ident(_) | CssToken::Delim('*'));
    if has_name {
        i = 1;
    }
    let mut classes = 0usize;
    while i < slice.len() {
        if !matches!(slice[i].token, CssToken::Delim('.')) {
            return false;
        }
        i += 1;
        if i >= slice.len() || !matches!(slice[i].token, CssToken::Ident(_)) {
            return false;
        }
        i += 1;
        classes += 1;
    }
    has_name || classes > 0
}

/// 校验 CSS Selectors 4 函数式伪元素（如 `::part(a b)`、`::highlight(x)`、`::picker(select)`、
/// `::scroll-button(...)`、`::view-transition-*(...)`）的内部参数记号流
/// （`::slotted(...)` 与 `::cue(...)` 由上层选择器解析器校验复合选择器）。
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
        "highlight" => non_ws.len() == 1 && matches!(non_ws[0], CssToken::Ident(_)),
        "picker" => matches!(
            non_ws.as_slice(),
            [CssToken::Ident(name)] if name.eq_ignore_ascii_case("select")
        ),
        "scroll-button" => match non_ws.as_slice() {
            [CssToken::Delim('*')] => true,
            [CssToken::Ident(dir)] => matches!(
                dir.to_ascii_lowercase().as_str(),
                "up" | "down"
                    | "left"
                    | "right"
                    | "block-start"
                    | "block-end"
                    | "inline-start"
                    | "inline-end"
            ),
            _ => false,
        },
        "view-transition-group"
        | "view-transition-image-pair"
        | "view-transition-old"
        | "view-transition-new"
        | "view-transition-group-children" => is_valid_view_transition_arg(inner),
        _ => false,
    }
}

/// 解析 CSS Selectors 4 `:lang(<ident-or-string>#)` 语言范围列表。
pub(crate) fn parse_lang_pseudo_args(
    inner: &[SpannedToken],
    offset: usize,
) -> Result<Vec<String>, ParseError> {
    let parts = split_top_level_commas(inner);
    if parts.is_empty() {
        return Err(ParseError::new(
            "invalid `:lang(...)` language tag list",
            offset,
        ));
    }
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let non_ws: Vec<&CssToken> = part
            .iter()
            .map(|t| &t.token)
            .filter(|t| !matches!(t, CssToken::Whitespace))
            .collect();
        match non_ws.as_slice() {
            [CssToken::Ident(s) | CssToken::String(s)] if !s.is_empty() => out.push(s.clone()),
            _ => {
                return Err(ParseError::new(
                    "invalid `:lang(...)` language tag list",
                    offset,
                ));
            }
        }
    }
    Ok(out)
}

/// 校验 `:state(<ident>)` 自定义状态伪类参数。
pub(crate) fn is_valid_state_pseudo_args(inner: &[SpannedToken]) -> bool {
    let non_ws: Vec<&CssToken> = inner
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    matches!(non_ws.as_slice(), [CssToken::Ident(_)])
}

/// 伪元素后允许尾随伪类的策略分级。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrailingPseudoPolicy {
    /// 不允许任何尾随伪类（如 `::before`、`::after`、`::marker`、`::slotted(...)`）。
    None,
    /// 仅允许用户交互伪类与仅含这些伪类的逻辑组合（`::file-selector-button`、裸 `::cue`）。
    UserActionOnly,
    /// 元素背书伪元素（`::part(...)`、`::details-content`、`::picker(select)`）：允许元素状态伪类
    /// 及仅含合法单复合状态伪类的逻辑组合，拒绝树结构伪类、`:inert`、`:has()`、标签/类/ID/属性与组合符。
    PartLike,
    /// `::scroll-button(...)`：允许用户交互伪类与 `:enabled` / `:disabled`。
    ScrollButton,
    /// `::scroll-marker`：允许用户交互伪类与 `:target-current`。
    ScrollMarker,
    /// `::scroll-marker-group`：仅允许 `:hover` 与 `:focus-within`。
    ScrollMarkerGroup,
    /// `::search-text`：仅允许 `:current`。
    CurrentOnly,
    /// `::selection`：仅允许 `:window-inactive`。
    WindowInactiveOnly,
    /// `::view-transition-*(...)`：仅允许 `:only-child`。
    OnlyChildOnly,
}

pub(crate) fn trailing_policy_for_pseudo_element(pe: &PseudoElement) -> TrailingPseudoPolicy {
    match pe {
        PseudoElement::Chained(_, second) => trailing_policy_for_pseudo_element(second),
        PseudoElement::Selection => TrailingPseudoPolicy::WindowInactiveOnly,
        PseudoElement::Other(name) if name == "file-selector-button" || name == "cue" => {
            TrailingPseudoPolicy::UserActionOnly
        }
        PseudoElement::Other(name)
            if name.starts_with("part(")
                || name == "details-content"
                || name.starts_with("picker(") =>
        {
            TrailingPseudoPolicy::PartLike
        }
        PseudoElement::Other(name) if name.starts_with("scroll-button(") => {
            TrailingPseudoPolicy::ScrollButton
        }
        PseudoElement::Other(name) if name == "scroll-marker" => TrailingPseudoPolicy::ScrollMarker,
        PseudoElement::Other(name) if name == "scroll-marker-group" => {
            TrailingPseudoPolicy::ScrollMarkerGroup
        }
        PseudoElement::Other(name) if name == "search-text" => TrailingPseudoPolicy::CurrentOnly,
        PseudoElement::Other(name) if name.starts_with("view-transition-") => {
            TrailingPseudoPolicy::OnlyChildOnly
        }
        _ => TrailingPseudoPolicy::None,
    }
}

fn is_scoping_pseudo_element(pe: &PseudoElement) -> bool {
    matches!(pe, PseudoElement::Slotted(_))
        || matches!(
            pe,
            PseudoElement::Other(name) if name.starts_with("part(") || name == "cue(...)"
        )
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
                    | "checkmark"
                    | "picker-icon"
                    | "interest-button"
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
        PseudoElement::Other(name) if name == "column" => {
            matches!(second, PseudoElement::Other(n) if n == "scroll-marker")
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

fn is_user_action_pseudo(pc: &PseudoClass) -> bool {
    matches!(
        pc,
        PseudoClass::Hover
            | PseudoClass::Active
            | PseudoClass::Focus
            | PseudoClass::FocusVisible
            | PseudoClass::FocusWithin
    )
}

pub(crate) fn is_pseudo_allowed_after(pc: &PseudoClass, policy: TrailingPseudoPolicy) -> bool {
    if let PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) = pc {
        return policy != TrailingPseudoPolicy::None
            && list
                .iter()
                .all(|c| is_complex_allowed_after_pseudo(c, policy));
    }
    match policy {
        TrailingPseudoPolicy::None => false,
        TrailingPseudoPolicy::UserActionOnly => is_user_action_pseudo(pc),
        TrailingPseudoPolicy::ScrollButton => {
            is_user_action_pseudo(pc) || matches!(pc, PseudoClass::Enabled | PseudoClass::Disabled)
        }
        TrailingPseudoPolicy::ScrollMarker => {
            is_user_action_pseudo(pc)
                || matches!(pc, PseudoClass::Vendor(name) if name == "target-current")
        }
        TrailingPseudoPolicy::ScrollMarkerGroup => {
            matches!(pc, PseudoClass::Hover | PseudoClass::FocusWithin)
        }
        TrailingPseudoPolicy::CurrentOnly => {
            matches!(pc, PseudoClass::Vendor(name) if name == "current")
        }
        TrailingPseudoPolicy::WindowInactiveOnly => {
            matches!(pc, PseudoClass::Vendor(name) if name == "window-inactive")
        }
        TrailingPseudoPolicy::OnlyChildOnly => matches!(pc, PseudoClass::OnlyChild),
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
            | PseudoClass::ReadWrite
            | PseudoClass::Target
            | PseudoClass::AnyLink
            | PseudoClass::Link
            | PseudoClass::Visited
            | PseudoClass::Open
            | PseudoClass::PopoverOpen
            | PseudoClass::Defined
            | PseudoClass::Modal
            | PseudoClass::Fullscreen
            | PseudoClass::Default
            | PseudoClass::Dir(_)
            | PseudoClass::Lang(_) => true,
            PseudoClass::Vendor(name) => {
                is_known_vendor_pseudo_class(name)
                    || (name != "current" && is_known_full_cascade_ident_pseudo_class(name))
                    || name == "state(...)"
            }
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

pub(crate) fn parse_legacy_single_colon_pseudo_element(name: &str) -> Option<PseudoElement> {
    match name.to_ascii_lowercase().as_str() {
        "before" => Some(PseudoElement::Before),
        "after" => Some(PseudoElement::After),
        "first-line" => Some(PseudoElement::Other("first-line".to_owned())),
        "first-letter" => Some(PseudoElement::Other("first-letter".to_owned())),
        _ => None,
    }
}

pub(crate) fn attach_pseudo_element(
    slot: &mut Option<PseudoElement>,
    chain_depth: &mut usize,
    next_pe: PseudoElement,
    profile: SelectorProfile,
    offset: usize,
) -> Result<(), ParseError> {
    if let Some(prev_pe) = slot.take() {
        if profile == SelectorProfile::FullCascade && can_chain_pseudo_element(&prev_pe, &next_pe) {
            *chain_depth += 1;
            if *chain_depth >= MAX_SELECTOR_DEPTH {
                return Err(ParseError::new(
                    "selector nesting exceeds maximum depth",
                    offset,
                ));
            }
            *slot = Some(PseudoElement::Chained(Box::new(prev_pe), Box::new(next_pe)));
            Ok(())
        } else {
            Err(ParseError::new(
                "only one pseudo-element is allowed per compound selector",
                offset,
            ))
        }
    } else {
        *slot = Some(next_pe);
        Ok(())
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
        "read-write" => Ok(PseudoClass::ReadWrite),
        "empty" => Ok(PseudoClass::Empty),
        "target" => Ok(PseudoClass::Target),
        "any-link" => Ok(PseudoClass::AnyLink),
        "link" => Ok(PseudoClass::Link),
        "visited" => Ok(PseudoClass::Visited),
        "inert" => Ok(PseudoClass::Inert),
        "open" => Ok(PseudoClass::Open),
        "popover-open" if profile == SelectorProfile::FullCascade => Ok(PseudoClass::PopoverOpen),
        "defined" if profile == SelectorProfile::FullCascade => Ok(PseudoClass::Defined),
        "modal" if profile == SelectorProfile::FullCascade => Ok(PseudoClass::Modal),
        "fullscreen" if profile == SelectorProfile::FullCascade => Ok(PseudoClass::Fullscreen),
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
                && (is_known_full_cascade_ident_pseudo_class(other)
                    || ((other.starts_with("-moz-") || other.starts_with("-webkit-"))
                        && is_known_vendor_pseudo_class(other))) =>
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
    let mut stack: Vec<DelimKind> = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        match tok.token {
            CssToken::Function(_) | CssToken::LeftParen => stack.push(DelimKind::Paren),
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
            CssToken::Comma if stack.is_empty() => {
                parts.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}
