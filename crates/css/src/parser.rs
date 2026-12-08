//! 统一 CSS 样式表与 inline `style` 文本解析器。
//!
//! `style="…"` 文本、`css!` 块（经 [`crate::lexer::tokens_to_css`] 还原）与
//! Tailwind 语料中的 CSS 文本都由本模块解析为同一套 [`ParsedDeclaration`] /
//! [`ParsedRule`] / [`ParsedSheet`]，确保整个系统只有一个 CSS 解析器。

use crate::at_rule::{
    ContainerQuery, KeyframeStop, KeyframesRule, MediaQueryList, PropertyRule, SupportsCondition,
    parse_container_query, parse_media_query_list, parse_supports_condition,
};
use crate::lexer::{CssToken, MacroToken, ParseError, SpannedToken, tokenize, tokens_to_css};
use crate::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, RelativeSelector, SelectorList,
    SelectorProfile, SimpleSelector, parse_selector_list,
};
use crate::value::{CssValue, parse_value_tokens};

/// 样式表嵌套块（`@media`/`@container`/`@supports`/`@layer`/嵌套规则）允许的最大深度。
pub const MAX_BLOCK_DEPTH: usize = 32;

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
    /// 样式规则：选择器 + 声明列表 + 生效所需外层条件（以及 `FullCascade` 的可选 `@layer` 名）。
    Style {
        /// 选择器列表。
        selector: SelectorList,
        /// 声明列表，按源码顺序。
        declarations: Vec<ParsedDeclaration>,
        /// 包围本规则的条件链（由外到内）。
        conditions: Vec<RuleCondition>,
        /// 若规则位于 `@layer <name> { … }` 中（仅 `FullCascade`），记录层名。
        layer: Option<String>,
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
    /// `FullCascade` 下 `@layer a, b, c;` 或 `@layer name { … }` 声明的层顺序。
    pub layer_order: Vec<String>,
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
    parse_rule_list(input, &tokens, &mut pos, profile, &[], None, 0, &mut sheet)?;
    Ok(sheet)
}

/// 直接解析 `css!` 宏收集到的保留空白边界的 [`MacroToken`] 序列。
///
/// # Errors
///
/// 词法重建失败或解析失败时返回 [`ParseError`]（同 [`parse_stylesheet`]）。
pub fn parse_css_tokens(
    tokens: &[MacroToken],
    profile: SelectorProfile,
) -> Result<ParsedSheet, ParseError> {
    let text = tokens_to_css(tokens)?;
    parse_stylesheet(&text, profile)
}

#[allow(clippy::too_many_arguments)]
fn parse_rule_list(
    src: &str,
    tokens: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    conditions: &[RuleCondition],
    layer: Option<&str>,
    depth: usize,
    sheet: &mut ParsedSheet,
) -> Result<(), ParseError> {
    if depth > MAX_BLOCK_DEPTH {
        return Err(ParseError::new(
            "stylesheet block nesting exceeds maximum depth",
            tokens.get(*pos).map_or(0, |t| t.span.offset),
        ));
    }
    while *pos < tokens.len() {
        skip_ws_and_semis(tokens, pos);
        if *pos >= tokens.len() {
            break;
        }
        if let CssToken::AtKeyword(name) = &tokens[*pos].token {
            let at_offset = tokens[*pos].span.offset;
            let lower = name.to_ascii_lowercase();
            *pos += 1;
            let (prelude_tokens, prelude, block) =
                take_prelude_and_block(src, tokens, pos, at_offset)?;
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
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        sheet,
                    )?;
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
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        sheet,
                    )?;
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
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        sheet,
                    )?;
                }
                "starting-style" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@starting-style` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    if !trim_ws(prelude_tokens).is_empty() {
                        return Err(ParseError::new(
                            "`@starting-style` does not take a prelude",
                            at_offset,
                        ));
                    }
                    let mut next = conditions.to_vec();
                    next.push(RuleCondition::StartingStyle);
                    let mut sub_pos = 0;
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        sheet,
                    )?;
                }
                "keyframes" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@keyframes` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let kf_name = match trim_ws(prelude_tokens) {
                        [
                            SpannedToken {
                                token: CssToken::Ident(n) | CssToken::String(n),
                                ..
                            },
                        ] if !n.is_empty() => n.as_str(),
                        _ => {
                            return Err(ParseError::new(
                                "`@keyframes` requires a single identifier or string name",
                                at_offset,
                            ));
                        }
                    };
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
                    let prop_name = match trim_ws(prelude_tokens) {
                        [
                            SpannedToken {
                                token: CssToken::Ident(n),
                                ..
                            },
                        ] if n.starts_with("--") && n.len() >= 3 => n.as_str(),
                        _ => {
                            return Err(ParseError::new(
                                "`@property` requires a single `--custom-property` identifier",
                                at_offset,
                            ));
                        }
                    };
                    let rule = parse_property_block(src, prop_name, block, at_offset)?;
                    sheet.rules.push(ParsedRule::Property(rule));
                }
                "layer" if profile == SelectorProfile::FullCascade => {
                    let names = parse_layer_names(prelude_tokens);
                    if let Some(block) = block {
                        let next_layer = names.first().map(String::as_str).or(layer);
                        if let Some(ln) = next_layer
                            && !sheet.layer_order.iter().any(|existing| existing == ln)
                        {
                            sheet.layer_order.push(ln.to_owned());
                        }
                        let mut sub_pos = 0;
                        parse_rule_list(
                            src,
                            block,
                            &mut sub_pos,
                            profile,
                            conditions,
                            next_layer,
                            depth + 1,
                            sheet,
                        )?;
                    } else {
                        for ln in names {
                            if !sheet.layer_order.iter().any(|existing| existing == &ln) {
                                sheet.layer_order.push(ln);
                            }
                        }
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
        let (_sel_tokens, selector_text, block) =
            take_prelude_and_block(src, tokens, pos, rule_start)?;
        let Some(block) = block else {
            return Err(ParseError::new(
                "expected `{ … }` declaration block after selector",
                rule_start,
            ));
        };
        let selector = parse_selector_list(selector_text.trim(), profile)?;
        selector.collect_class_hooks(&mut sheet.hooks);
        if profile == SelectorProfile::FullCascade {
            parse_style_block_with_nesting(
                src,
                block,
                selector,
                conditions,
                layer,
                depth + 1,
                sheet,
            )?;
        } else {
            let declarations = parse_declaration_list(src, block, true)?;
            sheet.rules.push(ParsedRule::Style {
                selector,
                declarations,
                conditions: conditions.to_vec(),
                layer: layer.map(str::to_owned),
            });
        }
    }
    Ok(())
}

/// 在 `FullCascade` 下解析可能含嵌套 at-rule / 嵌套选择器的样式规则体（按 CSS Nesting Level 1 展开）。
fn parse_style_block_with_nesting(
    src: &str,
    block: &[SpannedToken],
    selector: SelectorList,
    conditions: &[RuleCondition],
    layer: Option<&str>,
    depth: usize,
    sheet: &mut ParsedSheet,
) -> Result<(), ParseError> {
    if depth > MAX_BLOCK_DEPTH {
        return Err(ParseError::new(
            "nested style rule exceeds maximum depth",
            block.first().map_or(0, |t| t.span.offset),
        ));
    }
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
            let (_pt, prelude, at_block) = take_prelude_and_block(src, block, &mut pos, at_offset)?;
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
                        layer,
                        depth + 1,
                        &mut sub_sheet,
                    )?;
                    merge_hooks(&mut sheet.hooks, &sub_sheet.hooks);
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
            let (_pt, nested_sel_text, nested_block) =
                take_prelude_and_block(src, block, &mut nested_pos, block[item_start].span.offset)?;
            pos = nested_pos;
            if let Some(nested_block) = nested_block {
                let raw_nested_sel =
                    parse_selector_list(nested_sel_text.trim(), SelectorProfile::FullCascade)?;
                let composed_sel = desugar_nested_selector_list(&selector, &raw_nested_sel);
                composed_sel.collect_class_hooks(&mut sheet.hooks);
                let mut sub_sheet = ParsedSheet::default();
                parse_style_block_with_nesting(
                    src,
                    nested_block,
                    composed_sel,
                    conditions,
                    layer,
                    depth + 1,
                    &mut sub_sheet,
                )?;
                merge_hooks(&mut sheet.hooks, &sub_sheet.hooks);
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
            layer: layer.map(str::to_owned),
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
    if rule.syntax.is_none() || rule.inherits.is_none() {
        return Err(ParseError::new(
            "`@property` requires both `syntax` and `inherits` descriptors",
            offset,
        ));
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
        let (stop_tokens, _sel_text, stop_block) =
            take_prelude_and_block(src, block, &mut pos, stop_offset)?;
        let Some(stop_block) = stop_block else {
            return Err(ParseError::new(
                "expected `{ … }` block after keyframe stop selector",
                stop_offset,
            ));
        };
        let offsets = parse_keyframe_offsets(stop_tokens, stop_offset)?;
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

fn parse_keyframe_offsets(tokens: &[SpannedToken], offset: usize) -> Result<Vec<f64>, ParseError> {
    let mut offsets = Vec::new();
    for segment in tokens.split(|t| matches!(t.token, CssToken::Comma)) {
        let trimmed = trim_ws(segment);
        match trimmed {
            [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
            ] if kw.eq_ignore_ascii_case("from") => offsets.push(0.0),
            [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
            ] if kw.eq_ignore_ascii_case("to") => offsets.push(100.0),
            [
                SpannedToken {
                    token: CssToken::Percentage { value, .. },
                    span,
                },
            ] => {
                if !value.is_finite() || !(0.0..=100.0).contains(value) {
                    return Err(ParseError::new(
                        format!("keyframe stop `{value}%` must be within `0%..=100%`"),
                        span.offset,
                    ));
                }
                offsets.push(*value);
            }
            _ => {
                return Err(ParseError::new(
                    "invalid keyframe stop: expected `from`, `to`, or a `0%..=100%` percentage",
                    trimmed.first().map_or(offset, |t| t.span.offset),
                ));
            }
        }
    }
    Ok(offsets)
}

fn parse_layer_names(tokens: &[SpannedToken]) -> Vec<String> {
    let mut names = Vec::new();
    for seg in tokens.split(|t| matches!(t.token, CssToken::Comma)) {
        let mut name = String::new();
        for tok in trim_ws(seg) {
            match &tok.token {
                CssToken::Ident(s) => name.push_str(s),
                CssToken::Delim('.') => name.push('.'),
                _ => {}
            }
        }
        if !name.is_empty() {
            names.push(name);
        }
    }
    names
}

fn merge_hooks(dst: &mut Vec<String>, src: &[String]) {
    for h in src {
        if !dst.iter().any(|existing| existing == h) {
            dst.push(h.clone());
        }
    }
}

/// 按 CSS Nesting Level 1 把嵌套选择器相对父选择器展开：
/// - 若子选择器含 `&`，每处 `&` 替换为 `:is(<parent>)`（保留最大特异性）；
/// - 若子选择器不含 `&`，作为隐式后代选择器前置 `:is(<parent>) `。
fn desugar_nested_selector_list(parent: &SelectorList, nested: &SelectorList) -> SelectorList {
    let selectors = nested
        .selectors
        .iter()
        .map(|sel| {
            let mut replaced = false;
            let desugared = replace_nesting_in_complex(sel, parent, &mut replaced);
            if replaced {
                desugared
            } else {
                let mut tail = Vec::with_capacity(desugared.tail.len() + 1);
                tail.push((Combinator::Descendant, desugared.head));
                tail.extend(desugared.tail);
                ComplexSelector {
                    head: CompoundSelector {
                        element: None,
                        simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(
                            parent.selectors.clone(),
                        ))],
                        pseudo_element: None,
                    },
                    tail,
                }
            }
        })
        .collect();
    SelectorList { selectors }
}

fn replace_nesting_in_complex(
    sel: &ComplexSelector,
    parent: &SelectorList,
    replaced: &mut bool,
) -> ComplexSelector {
    ComplexSelector {
        head: replace_nesting_in_compound(&sel.head, parent, replaced),
        tail: sel
            .tail
            .iter()
            .map(|(comb, comp)| (*comb, replace_nesting_in_compound(comp, parent, replaced)))
            .collect(),
    }
}

fn replace_nesting_in_compound(
    comp: &CompoundSelector,
    parent: &SelectorList,
    replaced: &mut bool,
) -> CompoundSelector {
    let simples = comp
        .simples
        .iter()
        .map(|s| match s {
            SimpleSelector::Nesting => {
                *replaced = true;
                SimpleSelector::PseudoClass(PseudoClass::Is(parent.selectors.clone()))
            }
            SimpleSelector::PseudoClass(PseudoClass::Is(list)) => {
                SimpleSelector::PseudoClass(PseudoClass::Is(
                    list.iter()
                        .map(|c| replace_nesting_in_complex(c, parent, replaced))
                        .collect(),
                ))
            }
            SimpleSelector::PseudoClass(PseudoClass::Where(list)) => {
                SimpleSelector::PseudoClass(PseudoClass::Where(
                    list.iter()
                        .map(|c| replace_nesting_in_complex(c, parent, replaced))
                        .collect(),
                ))
            }
            SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
                SimpleSelector::PseudoClass(PseudoClass::Not(
                    list.iter()
                        .map(|c| replace_nesting_in_complex(c, parent, replaced))
                        .collect(),
                ))
            }
            SimpleSelector::PseudoClass(PseudoClass::Has(list)) => {
                SimpleSelector::PseudoClass(PseudoClass::Has(
                    list.iter()
                        .map(|rel| RelativeSelector {
                            leading: rel.leading,
                            selector: replace_nesting_in_complex(&rel.selector, parent, replaced),
                        })
                        .collect(),
                ))
            }
            other => other.clone(),
        })
        .collect();
    CompoundSelector {
        element: comp.element.clone(),
        simples,
        pseudo_element: comp.pseudo_element.clone(),
    }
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
    if value_tokens.is_empty() && !property.starts_with("--") {
        return Err(ParseError::new(
            format!("missing value for property `{property}`"),
            prop_span.offset,
        ));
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

type PreludeAndBlock<'a> = (&'a [SpannedToken], &'a str, Option<&'a [SpannedToken]>);

fn take_prelude_and_block<'a>(
    src: &'a str,
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    start_offset: usize,
) -> Result<PreludeAndBlock<'a>, ParseError> {
    let prelude_start = *pos;
    let mut depth = 0usize;
    while *pos < tokens.len() {
        match tokens[*pos].token {
            CssToken::LeftParen | CssToken::Function(_) | CssToken::LeftBracket => depth += 1,
            CssToken::RightParen | CssToken::RightBracket => depth = depth.saturating_sub(1),
            CssToken::Semicolon if depth == 0 => {
                let prelude_tokens = &tokens[prelude_start..*pos];
                let prelude = slice_source_ref(src, prelude_tokens);
                *pos += 1;
                return Ok((prelude_tokens, prelude, None));
            }
            CssToken::LeftBrace if depth == 0 => {
                let prelude_tokens = &tokens[prelude_start..*pos];
                let prelude = slice_source_ref(src, prelude_tokens);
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
                                return Ok((prelude_tokens, prelude, Some(block)));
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
    fn parse_css_tokens_preserves_exact_whitespace_and_rust_string_escapes() {
        use crate::lexer::MacroToken as Mt;
        use crate::syntax::Delimiter;

        let id = |s: &str, sp: bool| Mt::ident(s, sp);
        let p = |ch: char, sp: bool| Mt::punct(ch, sp);
        let lit = |s: &str, sp: bool| Mt::literal(s, sp);

        // 1. 复合选择器 vs 后代选择器、连续负值与普通/原始 Rust 字符串转义全部保真还原。
        let tokens = vec![
            // .a.b { translate: -10px -20px; box-shadow: inset -2px -4px 6px <hex black>; }
            p('.', false),
            id("a", false),
            p('.', false),
            id("b", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    id("translate", true),
                    p(':', false),
                    p('-', true),
                    lit("10px", false),
                    p('-', true),
                    lit("20px", false),
                    p(';', false),
                    id("box", true),
                    p('-', false),
                    id("shadow", false),
                    p(':', false),
                    id("inset", true),
                    p('-', true),
                    lit("2px", false),
                    p('-', true),
                    lit("4px", false),
                    lit("6px", true),
                    p('#', true),
                    lit("000", false),
                    p(';', false),
                ],
                true,
            ),
            // .a .b { color: red; }
            p('.', true),
            id("a", false),
            p('.', true),
            id("b", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    id("color", true),
                    p(':', false),
                    id("red", true),
                    p(';', false),
                ],
                true,
            ),
            // button.primary:hover { content: "a\nb"; }
            id("button", true),
            p('.', false),
            id("primary", false),
            p(':', false),
            id("hover", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    id("content", true),
                    p(':', false),
                    lit(r#""a\nb""#, true),
                    p(';', false),
                ],
                true,
            ),
            // .card :hover { content: r"\201C"; }
            p('.', true),
            id("card", false),
            p(':', true),
            id("hover", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    id("content", true),
                    p(':', false),
                    lit(r#"r"\201C""#, true),
                    p(';', false),
                ],
                true,
            ),
            // [data-open].on { width: calc(100% - 8px); }
            Mt::group(
                Delimiter::Bracket,
                vec![id("data", false), p('-', false), id("open", false)],
                true,
            ),
            p('.', false),
            id("on", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    id("width", true),
                    p(':', false),
                    id("calc", true),
                    Mt::group(
                        Delimiter::Parenthesis,
                        vec![
                            lit("100", false),
                            p('%', false),
                            p('-', true),
                            lit("8px", true),
                        ],
                        false,
                    ),
                    p(';', false),
                ],
                true,
            ),
        ];

        let sheet = parse_css_tokens(&tokens, SelectorProfile::Restricted).unwrap();
        assert_eq!(sheet.rules.len(), 5);
        assert_eq!(sheet.hooks, vec!["a", "b", "primary", "card", "on"]);

        // .a.b 是单个复合选择器（无 tail）；.a .b 有 Descendant tail。
        let ParsedRule::Style {
            selector: s0,
            declarations: d0,
            ..
        } = &sheet.rules[0]
        else {
            panic!("expected rule 0");
        };
        assert!(s0.selectors[0].tail.is_empty());
        assert_eq!(d0[0].property, "translate");
        assert!(matches!(
            &d0[0].value,
            CssValue::List { items, .. } if items.len() == 2
        ));
        assert_eq!(d0[1].property, "box-shadow");
        assert!(matches!(
            &d0[1].value,
            CssValue::List { items, .. } if items.len() == 5
        ));

        let ParsedRule::Style { selector: s1, .. } = &sheet.rules[1] else {
            panic!("expected rule 1");
        };
        assert_eq!(s1.selectors[0].tail.len(), 1);
        assert_eq!(s1.selectors[0].tail[0].0, Combinator::Descendant);

        // "a\nb" 按 Rust 转义解码为真实换行；r"\201C" 保留 CSS 转义为 U+201C。
        let ParsedRule::Style {
            selector: s2,
            declarations: d2,
            ..
        } = &sheet.rules[2]
        else {
            panic!("expected rule 2");
        };
        assert!(s2.selectors[0].tail.is_empty());
        assert_eq!(d2[0].value, CssValue::String("a\nb".to_owned()));

        let ParsedRule::Style {
            selector: s3,
            declarations: d3,
            ..
        } = &sheet.rules[3]
        else {
            panic!("expected rule 3");
        };
        assert_eq!(s3.selectors[0].tail.len(), 1);
        assert_eq!(d3[0].value, CssValue::String("\u{201C}".to_owned()));

        // [data-open].on 为单复合选择器且 calc(100% - 8px) 解析成功。
        let ParsedRule::Style {
            selector: s4,
            declarations: d4,
            ..
        } = &sheet.rules[4]
        else {
            panic!("expected rule 4");
        };
        assert!(s4.selectors[0].tail.is_empty());
        assert!(matches!(d4[0].value, CssValue::Calc(_)));

        // 字节串字面量拒绝。
        let bad = vec![
            p('.', false),
            id("x", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    id("content", true),
                    p(':', false),
                    lit(r#"b"abc""#, true),
                    p(';', false),
                ],
                true,
            ),
        ];
        assert!(parse_css_tokens(&bad, SelectorProfile::Restricted).is_err());
    }

    #[test]
    fn parse_css_tokens_handles_property_at_rule_and_raw_strings() {
        use crate::lexer::MacroToken as Mt;
        use crate::syntax::Delimiter;

        let id = |s: &str, sp: bool| Mt::ident(s, sp);
        let p = |ch: char, sp: bool| Mt::punct(ch, sp);
        let lit = |s: &str, sp: bool| Mt::literal(s, sp);

        let tokens = vec![
            // @property --sheen { syntax: r#"<color>"#; inherits: false; initial-value: transparent; }
            p('@', false),
            id("property", false),
            p('-', true),
            p('-', false),
            id("sheen", false),
            Mt::group(
                Delimiter::Brace,
                vec![
                    id("syntax", true),
                    p(':', false),
                    lit(r##"r#"<color>"#"##, true),
                    p(';', false),
                    id("inherits", true),
                    p(':', false),
                    id("false", true),
                    p(';', false),
                    id("initial", true),
                    p('-', false),
                    id("value", false),
                    p(':', false),
                    id("transparent", true),
                    p(';', false),
                ],
                true,
            ),
        ];
        let sheet = parse_css_tokens(&tokens, SelectorProfile::Restricted).unwrap();
        assert_eq!(sheet.rules.len(), 1);
        let ParsedRule::Property(prop) = &sheet.rules[0] else {
            panic!("expected @property rule");
        };
        assert_eq!(prop.name, "--sheen");
        assert_eq!(prop.syntax.as_deref(), Some("<color>"));
        assert_eq!(prop.inherits, Some(false));
        assert_eq!(prop.initial_value.as_deref(), Some("transparent"));
    }

    #[test]
    fn full_cascade_desugars_nested_selectors_specificity_hooks_and_layers() {
        let css = r#"
            @layer base, utilities;
            @layer utilities {
                #hero { &:hover { color: red; } }
                .a.b { .c { padding: 4px; } }
            }
        "#;
        let sheet = parse_stylesheet(css, SelectorProfile::FullCascade).unwrap();
        assert_eq!(sheet.layer_order, vec!["base", "utilities"]);
        assert_eq!(sheet.hooks, vec!["a", "b", "c"]);
        assert_eq!(sheet.rules.len(), 2);

        let ParsedRule::Style {
            selector: s0,
            layer: l0,
            ..
        } = &sheet.rules[0]
        else {
            panic!("expected style rule 0");
        };
        assert_eq!(l0.as_deref(), Some("utilities"));
        assert_eq!(s0.max_specificity().as_array(), [1, 1, 0]);

        let ParsedRule::Style {
            selector: s1,
            layer: l1,
            ..
        } = &sheet.rules[1]
        else {
            panic!("expected style rule 1");
        };
        assert_eq!(l1.as_deref(), Some("utilities"));
        assert_eq!(s1.max_specificity().as_array(), [0, 3, 0]);
    }

    #[test]
    fn rejects_invalid_at_rules_colors_and_selectors() {
        use crate::selector::parse_selector_list;
        use crate::value::{HueInterpolationMethod, parse_value};

        // At-rules with comments in preludes still succeed; invalid preludes/descriptors fail.
        assert!(
            parse_stylesheet(
                "@starting-style /* comment */ { .a { opacity: 0; } }",
                SelectorProfile::Restricted
            )
            .is_ok()
        );
        assert!(
            parse_stylesheet(
                "@keyframes /* spin */ spin { from /* 0 */ { opacity: 0; } to { opacity: 1; } }",
                SelectorProfile::Restricted
            )
            .is_ok()
        );
        assert!(
            parse_stylesheet(
                "@media not { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@media (40rem <= width > 64rem) { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@property --bad name { syntax: \"*\"; inherits: false; }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@property --missing-desc { syntax: \"*\"; }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@keyframes k { 120% { opacity: 0; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@keyframes k { NaN% { opacity: 0; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@supports ((display: flex) extra) { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );

        // Color channels & color-mix hue interpolation validation.
        assert!(parse_value("rgb(var(--ch) / 0.5)").is_err());
        assert!(parse_value("oklch(0.5 / 0.2)").is_err());
        assert!(parse_value("rgb(255, , 0)").is_err());
        assert!(parse_value("color-mix(in oklab garbage, red, blue)").is_err());
        assert!(parse_value("color-mix(in oklab longer hue, red, blue)").is_err());
        assert!(matches!(
            parse_value("color-mix(in oklch longer hue, red, blue)").unwrap(),
            CssValue::Color(CssColor::ColorMix {
                space: ColorSpace::Oklch,
                hue_method: Some(HueInterpolationMethod::Longer),
                ..
            })
        ));
        assert!(matches!(
            parse_value("dodgerblue").unwrap(),
            CssValue::Color(CssColor::Named {
                name: "dodgerblue",
                ..
            })
        ));

        // Selector An+B missing sign and pseudo-element inside :not()/:has() rejected.
        assert!(parse_selector_list(".a:nth-child(2n 1)", SelectorProfile::Restricted).is_err());
        assert!(parse_selector_list(".a:not(::before)", SelectorProfile::FullCascade).is_err());
        assert!(parse_selector_list(".a:has(::before)", SelectorProfile::FullCascade).is_err());

        // url(...) unquoted URLs, #id hashes, and nested query/recursion bounds.
        assert_eq!(
            parse_value("url(https://example.com/a.png)").unwrap(),
            CssValue::Function {
                name: "url".to_owned(),
                args: vec![CssValue::String("https://example.com/a.png".to_owned())],
            }
        );
        assert_eq!(
            parse_value("url(#icon)").unwrap(),
            CssValue::Function {
                name: "url".to_owned(),
                args: vec![CssValue::String("#icon".to_owned())],
            }
        );
        assert_eq!(
            parse_value("url(data:image/png;base64,AAA=)").unwrap(),
            CssValue::Function {
                name: "url".to_owned(),
                args: vec![CssValue::String("data:image/png;base64,AAA=".to_owned())],
            }
        );
        assert_eq!(
            parse_value("#clip-1").unwrap(),
            CssValue::Hash("clip-1".to_owned())
        );
        assert!(parse_value("url()").is_err());
        assert!(parse_value("url(a b.png)").is_err());
        assert!(
            parse_stylesheet(
                "@media ((width >= 40rem) (width < 64rem)) { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@media ((width >= 30rem) and) { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@media (width >= ) { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@container (min-width: ) { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_stylesheet(
                "@supports (display: ) { .a { color: red; } }",
                SelectorProfile::Restricted
            )
            .is_err()
        );

        let deep_parens = format!("{}1{}", "(".repeat(80), ")".repeat(80));
        assert!(parse_value(&deep_parens).is_err());
        let deep_is = format!("{}.a{}", ":is(".repeat(40), ")".repeat(40));
        assert!(parse_selector_list(&deep_is, SelectorProfile::FullCascade).is_err());
    }
}
