//! 统一 CSS 样式表与 inline `style` 文本解析器。
//!
//! `style="…"` 文本、样式表文本以及 `css!` 块（经 [`crate::lexer::tokens_to_css`] 还原）
//! 统一解析为同一套 [`ParsedDeclaration`] / [`ParsedRule`] / [`ParsedSheet`]；
//! S01 PR 1 引入并验证本解析器入口（`zenui-macro` 在 S01 后续 PR 随 `resolve` 引擎一同切换）。

use crate::at_rule::{
    ContainerQuery, KeyframeStop, KeyframesRule, MediaQueryList, PropertyRule, SupportsCondition,
    parse_container_query, parse_media_query_list, parse_supports_condition,
};
use crate::lexer::{
    CssToken, MacroToken, ParseError, SpannedToken, step_delim, tokenize, tokens_to_css,
};
use crate::selector::{
    Combinator, ComplexSelector, CompoundSelector, PseudoClass, RelativeSelector, SelectorList,
    SelectorProfile, SimpleSelector, parse_selector_list,
};
use crate::value::{CssValue, ListSeparator, MAX_VALUE_DEPTH, parse_value_tokens};

/// 样式表嵌套块（`@media`/`@container`/`@supports`/`@layer`/嵌套规则）允许的最大深度。
pub const MAX_BLOCK_DEPTH: usize = 32;

/// CSS 嵌套选择器展开后允许的最大复合选择器节点总数，防止 `& &` 指数膨胀。
const MAX_DESUGARED_SELECTOR_NODES: usize = 1024;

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
    /// `@keyframes` 关键帧定义（保留包围它的条件链，供展开期 `@supports` 静态裁剪）。
    Keyframes {
        /// 关键帧规则体。
        rule: KeyframesRule,
        /// 包围本定义的条件链（由外到内）。
        conditions: Vec<RuleCondition>,
    },
    /// `@property` 自定义属性登记（保留包围它的条件链，供展开期 `@supports` 静态裁剪）。
    Property {
        /// 自定义属性规则体。
        rule: PropertyRule,
        /// 包围本登记的条件链（由外到内）。
        conditions: Vec<RuleCondition>,
    },
}

/// 解析完成的一张样式表。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedSheet {
    /// 全部规则，按源码顺序。
    pub rules: Vec<ParsedRule>,
    /// 样式规则选择器声明的 class hook（按首次出现去重）。
    pub hooks: Vec<String>,
    /// `FullCascade` 下 `@layer a, b, c;` 或 `@layer name { … }` 声明的限定层名（按首次声明顺序；
    /// 段内特殊字符经 CSS 标识符转义，消费方按未转义 `.` 切分即可重建层级优先级）。
    pub layer_order: Vec<String>,
}

impl ParsedSheet {
    /// 按当前保留的样式规则（按首次出现顺序）重新收集 class hook 列表。
    pub fn rebuild_hooks(&mut self) {
        self.hooks.clear();
        for rule in &self.rules {
            if let ParsedRule::Style { selector, .. } = rule {
                selector.collect_class_hooks(&mut self.hooks);
            }
        }
    }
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
                                token: CssToken::Ident(n),
                                span,
                            },
                        ] if !n.is_empty() => {
                            if matches!(
                                n.to_ascii_lowercase().as_str(),
                                "none"
                                    | "default"
                                    | "initial"
                                    | "inherit"
                                    | "unset"
                                    | "revert"
                                    | "revert-layer"
                            ) {
                                return Err(ParseError::new(
                                    format!(
                                        "reserved keyword `{n}` cannot be used as an unquoted `@keyframes` name"
                                    ),
                                    span.offset,
                                ));
                            }
                            n.as_str()
                        }
                        [
                            SpannedToken {
                                token: CssToken::String(n),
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
                    sheet.rules.push(ParsedRule::Keyframes {
                        rule: kf,
                        conditions: conditions.to_vec(),
                    });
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
                    sheet.rules.push(ParsedRule::Property {
                        rule,
                        conditions: conditions.to_vec(),
                    });
                }
                "layer" if profile == SelectorProfile::FullCascade => {
                    let trimmed_prelude = trim_ws(prelude_tokens);
                    if let Some(block) = block {
                        let names = if trimmed_prelude.is_empty() {
                            Vec::new()
                        } else {
                            let parsed = parse_layer_names(trimmed_prelude, at_offset)?;
                            if parsed.len() != 1 {
                                return Err(ParseError::new(
                                    "`@layer` block accepts at most one layer name",
                                    at_offset,
                                ));
                            }
                            parsed
                        };
                        let qualified = names.into_iter().next().map(|child| match layer {
                            Some(parent) => format!("{parent}.{child}"),
                            None => child,
                        });
                        let next_layer = qualified.as_deref().or(layer);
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
                        if trimmed_prelude.is_empty() {
                            return Err(ParseError::new(
                                "`@layer` statement requires at least one layer name",
                                at_offset,
                            ));
                        }
                        let names = parse_layer_names(trimmed_prelude, at_offset)?;
                        for child in names {
                            let ln = match layer {
                                Some(parent) => format!("{parent}.{child}"),
                                None => child,
                            };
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
    let mut emitted_any = false;
    let flush_own_decls = |own_tokens: &mut Vec<SpannedToken>,
                           emitted: &mut bool,
                           out: &mut ParsedSheet|
     -> Result<(), ParseError> {
        if own_tokens.is_empty() {
            return Ok(());
        }
        let declarations = parse_declaration_list(src, own_tokens, true)?;
        own_tokens.clear();
        if !declarations.is_empty() {
            out.rules.push(ParsedRule::Style {
                selector: selector.clone(),
                declarations,
                conditions: conditions.to_vec(),
                layer: layer.map(str::to_owned),
            });
            *emitted = true;
        }
        Ok(())
    };
    let mut pos = 0;
    while pos < block.len() {
        skip_ws_and_semis(block, &mut pos);
        if pos >= block.len() {
            break;
        }
        // 嵌套条件 at-rule（如 `.bg-red-500\/50 { @supports (...) { background-color: ...; } }`）：
        // 继承外层选择器并叠加条件；先刷出之前累积的声明以保持严格源码顺序。
        if let CssToken::AtKeyword(name) = &block[pos].token {
            flush_own_decls(&mut own_decl_tokens, &mut emitted_any, sheet)?;
            let at_offset = block[pos].span.offset;
            let lower = name.to_ascii_lowercase();
            pos += 1;
            let (pt, prelude, at_block) = take_prelude_and_block(src, block, &mut pos, at_offset)?;
            let Some(at_block) = at_block else {
                return Err(ParseError::new(
                    format!("unsupported nested at-rule `@{lower}` without a block"),
                    at_offset,
                )
                .with_suggestion(
                    "nested at-rules inside a style block must be `@media`, `@container`, `@supports`, or `@starting-style` with a `{ … }` block",
                ));
            };
            let cond = match lower.as_str() {
                "media" => RuleCondition::Media(parse_media_query_list(
                    prelude.trim(),
                    SelectorProfile::FullCascade,
                )?),
                "container" => RuleCondition::Container(parse_container_query(
                    prelude.trim(),
                    SelectorProfile::FullCascade,
                )?),
                "supports" => RuleCondition::Supports(parse_supports_condition(
                    prelude.trim(),
                    SelectorProfile::FullCascade,
                )?),
                "starting-style" => {
                    if !trim_ws(pt).is_empty() {
                        return Err(ParseError::new(
                            "`@starting-style` does not take a prelude",
                            at_offset,
                        ));
                    }
                    RuleCondition::StartingStyle
                }
                other => {
                    return Err(ParseError::new(
                        format!("unsupported nested at-rule `@{other}`"),
                        at_offset,
                    )
                    .with_suggestion(
                        "nested at-rules inside a style block must be `@media`, `@container`, `@supports`, or `@starting-style`",
                    ));
                }
            };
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
            if !sub_sheet.rules.is_empty() {
                emitted_any = true;
            }
            sheet.rules.extend(sub_sheet.rules);
            continue;
        }
        let item_start = pos;
        let is_custom_decl = is_custom_prop_decl_start(&block[item_start..]);
        let mut delim_depth = 0usize;
        let mut saw_brace = false;
        while pos < block.len() {
            match block[pos].token {
                CssToken::LeftParen | CssToken::Function(_) | CssToken::LeftBracket => {
                    delim_depth += 1;
                }
                CssToken::RightParen | CssToken::RightBracket => {
                    delim_depth = delim_depth.saturating_sub(1);
                }
                CssToken::LeftBrace if is_custom_decl => {
                    delim_depth += 1;
                }
                CssToken::RightBrace if is_custom_decl => {
                    delim_depth = delim_depth.saturating_sub(1);
                }
                CssToken::LeftBrace if delim_depth == 0 => {
                    saw_brace = true;
                    break;
                }
                CssToken::Semicolon if delim_depth == 0 => {
                    pos += 1;
                    break;
                }
                _ => {}
            }
            pos += 1;
        }
        if saw_brace {
            flush_own_decls(&mut own_decl_tokens, &mut emitted_any, sheet)?;
            let mut nested_pos = item_start;
            let nested_offset = block[item_start].span.offset;
            let (_pt, nested_sel_text, nested_block) =
                take_prelude_and_block(src, block, &mut nested_pos, nested_offset)?;
            pos = nested_pos;
            if let Some(nested_block) = nested_block {
                let raw_nested_sel =
                    parse_selector_list(nested_sel_text.trim(), SelectorProfile::FullCascade)?;
                let composed_sel =
                    desugar_nested_selector_list(&selector, &raw_nested_sel, nested_offset)?;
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
                if !sub_sheet.rules.is_empty() {
                    emitted_any = true;
                }
                sheet.rules.extend(sub_sheet.rules);
            }
        } else {
            own_decl_tokens.extend_from_slice(&block[item_start..pos]);
        }
    }
    flush_own_decls(&mut own_decl_tokens, &mut emitted_any, sheet)?;
    if !emitted_any {
        sheet.rules.push(ParsedRule::Style {
            selector,
            declarations: Vec::new(),
            conditions: conditions.to_vec(),
            layer: layer.map(str::to_owned),
        });
    }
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
    // CSS Properties & Values Level 1：非通用语法（`syntax != "*"`）必须提供非空 `initial-value`。
    if let Some(ref syntax) = rule.syntax {
        let trimmed_syntax = syntax.trim();
        if trimmed_syntax.is_empty() {
            return Err(ParseError::new(
                "`@property` `syntax` descriptor cannot be empty",
                offset,
            ));
        }
        if trimmed_syntax != "*" {
            let missing_or_empty = rule
                .initial_value
                .as_deref()
                .is_none_or(|v| v.trim().is_empty());
            if missing_or_empty {
                return Err(ParseError::new(
                    "`@property` with non-universal `syntax` requires a non-empty `initial-value`",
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

/// 按 CSS Cascade Level 5 严格解析 `@layer` 名称列表（`<ident> [ '.' <ident> ]*`，禁止点号周围空白与杂散记号）。
fn parse_layer_names(tokens: &[SpannedToken], offset: usize) -> Result<Vec<String>, ParseError> {
    let mut names = Vec::new();
    for seg in tokens.split(|t| matches!(t.token, CssToken::Comma)) {
        let trimmed = trim_ws(seg);
        if trimmed.is_empty() {
            return Err(ParseError::new("empty `@layer` name", offset));
        }
        let mut name = String::new();
        let mut expect_ident = true;
        for tok in trimmed {
            if expect_ident {
                let CssToken::Ident(s) = &tok.token else {
                    return Err(ParseError::new(
                        "expected identifier in `@layer` name",
                        tok.span.offset,
                    ));
                };
                name.push_str(&crate::at_rule::escape_css_ident(s));
                expect_ident = false;
            } else if matches!(tok.token, CssToken::Delim('.')) {
                name.push('.');
                expect_ident = true;
            } else {
                return Err(ParseError::new(
                    "unexpected token in `@layer` name (use `.` for sub-layers or `,` between layer names)",
                    tok.span.offset,
                ));
            }
        }
        if expect_ident {
            return Err(ParseError::new(
                "`@layer` name cannot end with `.`",
                trimmed.last().map_or(offset, |t| t.span.offset),
            ));
        }
        names.push(name);
    }
    Ok(names)
}

fn merge_hooks(dst: &mut Vec<String>, src: &[String]) {
    for h in src {
        if !dst.iter().any(|existing| existing == h) {
            dst.push(h.clone());
        }
    }
}

fn count_complex_nodes(sel: &ComplexSelector) -> usize {
    let mut n = 1usize;
    n = n.saturating_add(count_compound_nodes(&sel.head));
    for (_, comp) in &sel.tail {
        n = n.saturating_add(count_compound_nodes(comp));
    }
    n
}

fn count_compound_nodes(comp: &CompoundSelector) -> usize {
    let mut n = 1usize;
    for s in &comp.simples {
        match s {
            SimpleSelector::PseudoClass(
                PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list),
            ) => {
                for c in list {
                    n = n.saturating_add(count_complex_nodes(c));
                }
            }
            SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
                for r in rels {
                    n = n.saturating_add(count_complex_nodes(&r.selector));
                }
            }
            _ => {}
        }
    }
    n
}

/// 按 CSS Nesting Level 1 把嵌套选择器相对父选择器展开：
/// - 若子选择器含 `&`，每处 `&` 替换为 `:is(<parent>)`（保留最大特异性）；
/// - 若子选择器不含 `&`，作为隐式后代选择器前置 `:is(<parent>) `。
fn desugar_nested_selector_list(
    parent: &SelectorList,
    nested: &SelectorList,
    offset: usize,
) -> Result<SelectorList, ParseError> {
    let parent_cost: usize = parent
        .selectors
        .iter()
        .map(count_complex_nodes)
        .fold(0usize, usize::saturating_add);
    let mut remaining = MAX_DESUGARED_SELECTOR_NODES;
    let mut selectors = Vec::with_capacity(nested.selectors.len());
    for sel in &nested.selectors {
        let mut replaced = false;
        let desugared = replace_nesting_in_complex(
            sel,
            parent,
            parent_cost,
            &mut replaced,
            &mut remaining,
            offset,
        )?;
        if replaced {
            selectors.push(desugared);
        } else {
            if remaining < parent_cost.max(1) {
                return Err(ParseError::new(
                    "nested selector expansion exceeds maximum node budget",
                    offset,
                ));
            }
            remaining -= parent_cost.max(1);
            let mut tail = Vec::with_capacity(desugared.tail.len() + 1);
            tail.push((Combinator::Descendant, desugared.head));
            tail.extend(desugared.tail);
            selectors.push(ComplexSelector {
                head: CompoundSelector {
                    element: None,
                    simples: vec![SimpleSelector::PseudoClass(PseudoClass::Is(
                        parent.selectors.clone(),
                    ))],
                    pseudo_element: None,
                },
                tail,
            });
        }
    }
    Ok(SelectorList { selectors })
}

fn replace_nesting_in_complex(
    sel: &ComplexSelector,
    parent: &SelectorList,
    parent_cost: usize,
    replaced: &mut bool,
    remaining: &mut usize,
    offset: usize,
) -> Result<ComplexSelector, ParseError> {
    let head =
        replace_nesting_in_compound(&sel.head, parent, parent_cost, replaced, remaining, offset)?;
    let mut tail = Vec::with_capacity(sel.tail.len());
    for (comb, comp) in &sel.tail {
        tail.push((
            *comb,
            replace_nesting_in_compound(comp, parent, parent_cost, replaced, remaining, offset)?,
        ));
    }
    Ok(ComplexSelector { head, tail })
}

fn replace_nesting_in_compound(
    comp: &CompoundSelector,
    parent: &SelectorList,
    parent_cost: usize,
    replaced: &mut bool,
    remaining: &mut usize,
    offset: usize,
) -> Result<CompoundSelector, ParseError> {
    if *remaining == 0 {
        return Err(ParseError::new(
            "nested selector expansion exceeds maximum node budget",
            offset,
        ));
    }
    *remaining -= 1;
    let mut simples = Vec::with_capacity(comp.simples.len());
    for s in &comp.simples {
        let next = match s {
            SimpleSelector::Nesting => {
                let cost = parent_cost.max(1);
                if *remaining < cost {
                    return Err(ParseError::new(
                        "nested selector expansion exceeds maximum node budget",
                        offset,
                    ));
                }
                *remaining -= cost;
                *replaced = true;
                SimpleSelector::PseudoClass(PseudoClass::Is(parent.selectors.clone()))
            }
            SimpleSelector::PseudoClass(PseudoClass::Is(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::Is(out))
            }
            SimpleSelector::PseudoClass(PseudoClass::Where(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::Where(out))
            }
            SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for c in list {
                    out.push(replace_nesting_in_complex(
                        c,
                        parent,
                        parent_cost,
                        replaced,
                        remaining,
                        offset,
                    )?);
                }
                SimpleSelector::PseudoClass(PseudoClass::Not(out))
            }
            SimpleSelector::PseudoClass(PseudoClass::Has(list)) => {
                let mut out = Vec::with_capacity(list.len());
                for rel in list {
                    out.push(RelativeSelector {
                        leading: rel.leading,
                        selector: replace_nesting_in_complex(
                            &rel.selector,
                            parent,
                            parent_cost,
                            replaced,
                            remaining,
                            offset,
                        )?,
                    });
                }
                SimpleSelector::PseudoClass(PseudoClass::Has(out))
            }
            other => other.clone(),
        };
        simples.push(next);
    }
    Ok(CompoundSelector {
        element: comp.element.clone(),
        simples,
        pseudo_element: comp.pseudo_element.clone(),
    })
}

/// 判断词法切片是否以自定义属性声明头部（`--ident :`）开头。
fn is_custom_prop_decl_start(tokens: &[SpannedToken]) -> bool {
    let mut iter = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace));
    let Some(SpannedToken {
        token: CssToken::Ident(name),
        ..
    }) = iter.next()
    else {
        return false;
    };
    if !name.starts_with("--") || name.len() <= 2 {
        return false;
    }
    matches!(
        iter.next(),
        Some(SpannedToken {
            token: CssToken::Colon,
            ..
        })
    )
}

/// 校验自定义属性任意 `<declaration-value>` 记号流：要求 `()`/`[]`/`{}` 平衡且不超过最大嵌套深度、无顶层 `;`。
fn validate_custom_declaration_tokens(tokens: &[SpannedToken]) -> Result<(), ParseError> {
    let mut stack: Vec<(u8, usize)> = Vec::new();
    for tok in tokens {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        "CSS custom property nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
                stack.push((b')', tok.span.offset));
            }
            CssToken::LeftBracket => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        "CSS custom property nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
                stack.push((b']', tok.span.offset));
            }
            CssToken::LeftBrace => {
                if stack.len() >= MAX_VALUE_DEPTH {
                    return Err(ParseError::new(
                        "CSS custom property nesting exceeds maximum depth",
                        tok.span.offset,
                    ));
                }
                stack.push((b'}', tok.span.offset));
            }
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                let expected = match tok.token {
                    CssToken::RightParen => b')',
                    CssToken::RightBracket => b']',
                    CssToken::RightBrace => b'}',
                    _ => unreachable!(),
                };
                if stack.pop().map(|(c, _)| c) != Some(expected) {
                    return Err(ParseError::new(
                        format!("unexpected `{}` in custom property value", expected as char),
                        tok.span.offset,
                    ));
                }
            }
            CssToken::Semicolon if stack.is_empty() => {
                return Err(ParseError::new(
                    "unexpected top-level `;` in custom property value",
                    tok.span.offset,
                ));
            }
            _ => {}
        }
    }
    if let Some((_, open_offset)) = stack.last() {
        return Err(ParseError::new(
            "unterminated delimiter in custom property value",
            *open_offset,
        ));
    }
    Ok(())
}

fn parse_declaration_list(
    src: &str,
    tokens: &[SpannedToken],
    allow_important: bool,
) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut stmt_is_custom = is_custom_prop_decl_start(tokens);
    let mut stack: Vec<(u8, usize)> = Vec::new();
    for idx in 0..=tokens.len() {
        let is_end = idx == tokens.len();
        let is_semi =
            !is_end && stack.is_empty() && matches!(tokens[idx].token, CssToken::Semicolon);
        if !is_end && !is_semi {
            match tokens[idx].token {
                CssToken::LeftParen | CssToken::Function(_) => {
                    if stack.len() >= MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS declaration nesting exceeds maximum depth",
                            tokens[idx].span.offset,
                        ));
                    }
                    stack.push((b')', tokens[idx].span.offset));
                }
                CssToken::LeftBracket => {
                    if stack.len() >= MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS declaration nesting exceeds maximum depth",
                            tokens[idx].span.offset,
                        ));
                    }
                    stack.push((b']', tokens[idx].span.offset));
                }
                CssToken::LeftBrace => {
                    if stmt_is_custom {
                        if stack.len() >= MAX_VALUE_DEPTH {
                            return Err(ParseError::new(
                                "CSS custom property nesting exceeds maximum depth",
                                tokens[idx].span.offset,
                            ));
                        }
                        stack.push((b'}', tokens[idx].span.offset));
                    } else if stack.is_empty() {
                        return Err(ParseError::new(
                            "nested rules are not allowed inside a declaration block",
                            tokens[idx].span.offset,
                        ));
                    } else {
                        return Err(ParseError::new(
                            "unexpected `{` inside standard CSS declaration",
                            tokens[idx].span.offset,
                        ));
                    }
                }
                CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                    let expected = match tokens[idx].token {
                        CssToken::RightParen => b')',
                        CssToken::RightBracket => b']',
                        CssToken::RightBrace => b'}',
                        _ => unreachable!(),
                    };
                    if stack.pop().map(|(c, _)| c) != Some(expected) {
                        return Err(ParseError::new(
                            format!("unexpected `{}` in declaration value", expected as char),
                            tokens[idx].span.offset,
                        ));
                    }
                }
                _ => {}
            }
            continue;
        }
        if let Some((_, open_offset)) = stack.last() {
            return Err(ParseError::new(
                "unterminated delimiter in declaration value",
                *open_offset,
            ));
        }
        let raw_slice = &tokens[start..idx];
        start = idx + 1;
        stmt_is_custom = is_custom_prop_decl_start(tokens.get(start..).unwrap_or(&[]));
        let Some(first_non_ws) = raw_slice
            .iter()
            .position(|t| !matches!(t.token, CssToken::Whitespace))
        else {
            continue;
        };
        // 保留尾部空白供自定义属性区分 `--x:;`（空）与 `--x: ;`（单空格记号）。
        out.push(parse_single_declaration(
            src,
            &raw_slice[first_non_ws..],
            allow_important,
        )?);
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
        if prop.len() == 2 {
            return Err(ParseError::new(
                "custom property name must contain at least one character after `--`",
                prop_span.offset,
            ));
        }
        prop.clone()
    } else {
        prop.to_ascii_lowercase()
    };
    let after_prop = &tokens[1..];
    let Some(colon_rel) = after_prop
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
    else {
        return Err(ParseError::new(
            format!("expected `:` after property `{property}`"),
            prop_span.offset,
        ));
    };
    if !matches!(after_prop[colon_rel].token, CssToken::Colon) {
        return Err(ParseError::new(
            format!("expected `:` after property `{property}`"),
            prop_span.offset,
        ));
    }
    let raw_after_colon = &after_prop[colon_rel + 1..];
    let mut value_tokens = trim_ws(raw_after_colon);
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
    // CSS Syntax Level 3 `<declaration-value>` 禁止在尾部 `!important` 之外出现顶层 `!`。
    let mut bang_depth = 0usize;
    for tok in value_tokens {
        match tok.token {
            CssToken::LeftParen
            | CssToken::Function(_)
            | CssToken::LeftBracket
            | CssToken::LeftBrace => bang_depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                bang_depth = bang_depth.saturating_sub(1);
            }
            CssToken::Delim('!') if bang_depth == 0 => {
                return Err(ParseError::new(
                    "unexpected top-level `!` in declaration value",
                    tok.span.offset,
                ));
            }
            _ => {}
        }
    }
    if value_tokens.is_empty() && !property.starts_with("--") {
        return Err(ParseError::new(
            format!("missing value for property `{property}`"),
            prop_span.offset,
        ));
    }
    // 自定义属性中 `--x: ;`（含空白且未携带 `!important`）是合法单空格记号，
    // 与完全空的 `--x:;` 及剥离 `!important` 后为空的 `--x: !important` 区分。
    let raw_value = if property.starts_with("--")
        && !important
        && value_tokens.is_empty()
        && raw_after_colon
            .first()
            .is_some_and(|t| matches!(t.token, CssToken::Whitespace))
    {
        " ".to_owned()
    } else {
        slice_source(src, value_tokens)
    };
    let value = match parse_value_tokens(value_tokens) {
        Ok(v) => v,
        Err(_) if property.starts_with("--") => {
            validate_custom_declaration_tokens(value_tokens)?;
            CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens))
        }
        Err(err) => return Err(err),
    };
    if !property.starts_with("--")
        && matches!(
            &value,
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } if items.iter().any(|item| matches!(item, CssValue::Empty))
        )
    {
        return Err(ParseError::new(
            format!("empty comma-separated item in `{property}` value"),
            prop_span.offset,
        ));
    }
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
    let mut stack = Vec::new();
    while *pos < tokens.len() {
        if stack.is_empty() {
            match tokens[*pos].token {
                CssToken::Semicolon => {
                    let prelude_tokens = &tokens[prelude_start..*pos];
                    let prelude = slice_source_ref(src, prelude_tokens);
                    *pos += 1;
                    return Ok((prelude_tokens, prelude, None));
                }
                CssToken::LeftBrace => {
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
        }
        step_delim(&mut stack, &tokens[*pos].token)
            .map_err(|msg| ParseError::new(msg, tokens[*pos].span.offset))?;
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
#[path = "parser_tests.rs"]
mod tests;
