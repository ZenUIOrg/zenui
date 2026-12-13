//! 统一 CSS 样式表与 inline `style` 文本解析器。
//!
//! `style="…"` 文本、样式表文本以及 `css!` 块（经 [`crate::lexer::tokens_to_css`] 还原）
//! 统一解析为同一套 [`ParsedDeclaration`] / [`ParsedRule`] / [`ParsedSheet`]。

use std::collections::HashSet;
use std::sync::Arc;

use crate::at_rule::{
    ContainerQuery, KeyframesRule, MAX_LAYER_NAME_BYTES, MAX_PARSED_RULES_PER_SHEET,
    MediaQueryList, PropertyRule, SupportsCondition, parse_container_query, parse_keyframes_block,
    parse_media_query_list, parse_supports_condition,
};
use crate::lexer::{
    CssToken, DelimKind, MacroToken, ParseError, SpannedToken, step_delim, tokenize, tokens_to_css,
};
use crate::parser_nesting::{
    MAX_STYLESHEET_DESUGARED_SELECTOR_NODES, count_selector_list_nodes,
    desugar_nested_selector_list, desugar_top_level_nesting, live_selector_list,
    spend_sheet_nesting_budget,
};
use crate::selector::{
    SelectorList, SelectorProfile, parse_nested_selector_list, parse_selector_list,
};
use crate::value::{
    CssValue, ListSeparator, MAX_VALUE_DEPTH, is_recoverable_subst_error, parse_value_tokens,
    tokens_contain_var_or_attr, validate_declaration_value_tokens,
};

/// 样式表嵌套块（`@media`/`@container`/`@supports`/`@layer`/嵌套规则）允许的最大深度。
pub const MAX_BLOCK_DEPTH: usize = 32;

/// 声明列表解析模式（控制 `!important`、`FullCascade` 容错与 `@property initial-value` 的记号流准入）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclListMode {
    Style,
    StyleFullCascade,
    Keyframes,
    PropertyRule,
}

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
        /// 包围本规则的条件链（由外到内，块内规则共享 `Arc` 切片零克隆放大）。
        conditions: Arc<[RuleCondition]>,
        /// 若规则位于 `@layer` 块中（仅 `FullCascade`），记录限定层名（块内规则共享 `Arc<str>`）；
        /// 匿名 `@layer { … }` 分配互不冲突的合成段 `(anonymous#N)`，与外层父层及无层规则区分。
        layer: Option<Arc<str>>,
    },
    /// `@keyframes` 关键帧定义（保留包围它的条件链，供展开期 `@supports` 静态裁剪）。
    Keyframes {
        /// 关键帧规则体。
        rule: KeyframesRule,
        /// 包围本定义的条件链（由外到内）。
        conditions: Arc<[RuleCondition]>,
    },
    /// `@property` 自定义属性登记（保留包围它的条件链与可选 `@layer` 层名）。
    Property {
        /// 自定义属性规则体。
        rule: PropertyRule,
        /// 包围本登记的条件链（由外到内）。
        conditions: Arc<[RuleCondition]>,
        /// 若登记位于 `@layer` 块中（仅 `FullCascade`），记录限定层名。
        layer: Option<Arc<str>>,
    },
}

/// `FullCascade` 下单次 `@layer` 声明（语句或块）与其包围的文档级条件链。
///
/// 按 CSS Cascade 5，位于 `@media` / `@supports` 内的 `@layer` 仅在对应文档级条件
/// 激活时建立或参与层序；元素级 `@container` 与 `@starting-style` 不门控层序。
#[derive(Clone, Debug, PartialEq)]
pub struct LayerOrderDecl {
    /// 限定层名（具名段经 CSS 标识符转义，匿名块为 `(anonymous#N)`）。
    pub name: String,
    /// 包围本层声明的文档级条件链（仅保留 `Media` 与 `Supports`，由外到内）。
    pub conditions: Vec<RuleCondition>,
}

/// 解析完成的一张样式表。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedSheet {
    /// 全部规则，按源码顺序。
    pub rules: Vec<ParsedRule>,
    /// 样式规则选择器声明的 class hook（按首次出现去重）。
    pub hooks: Vec<String>,
    /// `FullCascade` 下 `@layer a, b, c;`、`@layer name { … }` 或匿名 `@layer { … }` 声明的限定层名
    /// （按首次声明顺序；具名段经 CSS 标识符转义，匿名块分配不可碰撞的合成段 `(anonymous#N)`，
    /// 消费方按未转义 `.` 切分即可重建层级优先级）。
    pub layer_order: Vec<String>,
    /// 带文档级条件（`@media` / `@supports`）的 `@layer` 声明顺序；用于求值阶段跳过未激活条件块中的 `@layer`。
    pub layer_decls: Vec<LayerOrderDecl>,
}

impl ParsedSheet {
    /// 按当前保留的样式规则（按首次出现顺序）重新收集 class hook 列表。
    pub fn rebuild_hooks(&mut self) {
        self.hooks.clear();
        let mut seen = HashSet::new();
        for rule in &self.rules {
            if let ParsedRule::Style { selector, .. } = rule {
                selector.collect_class_hooks_into(&mut self.hooks, &mut seen);
            }
        }
    }
}

struct SheetBuilder {
    sheet: ParsedSheet,
    seen_hooks: HashSet<String>,
    seen_layers: HashSet<String>,
    remaining_nesting_nodes: usize,
}

impl Default for SheetBuilder {
    fn default() -> Self {
        Self {
            sheet: ParsedSheet::default(),
            seen_hooks: HashSet::new(),
            seen_layers: HashSet::new(),
            remaining_nesting_nodes: MAX_STYLESHEET_DESUGARED_SELECTOR_NODES,
        }
    }
}

impl SheetBuilder {
    fn record_hooks(&mut self, selector: &SelectorList) {
        selector.collect_class_hooks_into(&mut self.sheet.hooks, &mut self.seen_hooks);
    }

    fn push_rule(&mut self, rule: ParsedRule, offset: usize) -> Result<(), ParseError> {
        if self.sheet.rules.len() >= MAX_PARSED_RULES_PER_SHEET {
            return Err(ParseError::new(
                format!("stylesheet exceeds maximum rule count ({MAX_PARSED_RULES_PER_SHEET})"),
                offset,
            ));
        }
        self.sheet.rules.push(rule);
        Ok(())
    }

    fn record_layer(
        &mut self,
        name: &str,
        conditions: &[RuleCondition],
        offset: usize,
    ) -> Result<(), ParseError> {
        if self.seen_layers.insert(name.to_owned()) {
            if self.sheet.layer_order.len() >= MAX_PARSED_RULES_PER_SHEET {
                return Err(ParseError::new(
                    format!(
                        "stylesheet exceeds maximum `@layer` count ({MAX_PARSED_RULES_PER_SHEET})"
                    ),
                    offset,
                ));
            }
            self.sheet.layer_order.push(name.to_owned());
        }
        let doc_conditions: Vec<RuleCondition> = conditions
            .iter()
            .filter(|c| matches!(c, RuleCondition::Media(_) | RuleCondition::Supports(_)))
            .cloned()
            .collect();
        if self.sheet.layer_decls.iter().any(|existing| {
            existing.name == name
                && (existing.conditions.is_empty() || existing.conditions == doc_conditions)
        }) {
            return Ok(());
        }
        if self.sheet.layer_decls.len() >= MAX_PARSED_RULES_PER_SHEET {
            return Err(ParseError::new(
                format!(
                    "stylesheet exceeds maximum `@layer` declaration count ({MAX_PARSED_RULES_PER_SHEET})"
                ),
                offset,
            ));
        }
        self.sheet.layer_decls.push(LayerOrderDecl {
            name: name.to_owned(),
            conditions: doc_conditions,
        });
        Ok(())
    }
}

fn qualify_layer_name(
    parent: Option<&Arc<str>>,
    child: &str,
    offset: usize,
) -> Result<Arc<str>, ParseError> {
    let total_len = parent.map_or(child.len(), |p| {
        p.len().saturating_add(1).saturating_add(child.len())
    });
    if total_len > MAX_LAYER_NAME_BYTES {
        return Err(ParseError::new(
            format!("`@layer` qualified name exceeds maximum byte length ({MAX_LAYER_NAME_BYTES})"),
            offset,
        ));
    }
    Ok(match parent {
        Some(p) => Arc::from(format!("{p}.{child}")),
        None => Arc::from(child),
    })
}

fn extend_conditions(base: &Arc<[RuleCondition]>, cond: RuleCondition) -> Arc<[RuleCondition]> {
    let mut next = Vec::with_capacity(base.len() + 1);
    next.extend(base.iter().cloned());
    next.push(cond);
    Arc::from(next)
}

/// 解析 inline `style="…"` 声明列表。
///
/// # Errors
///
/// 声明缺少 `:`、属性名非法、值语法错误或出现非法块结构时返回 [`ParseError`]。
pub fn parse_inline_style(input: &str) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let tokens = tokenize(input)?;
    parse_declaration_list(input, &tokens, DeclListMode::Style)
}

/// 按 `FullCascade` 参考容错语义解析 inline `style="…"` 声明列表：
/// 单条含畸形 `var()` / `attr()` 替换语法的声明按 CSS 规范丢弃而不中止整条列表，
/// 结构性语法错误（未闭合括号、嵌套超限、顶层 `!` 等）仍显式返回错误。
///
/// # Errors
///
/// 词法非法、缺少 `:`、未闭合括号、嵌套超限或出现非法块结构时返回 [`ParseError`]。
pub fn parse_inline_style_full_cascade(input: &str) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let tokens = tokenize(input)?;
    parse_declaration_list(input, &tokens, DeclListMode::StyleFullCascade)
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
    let mut builder = SheetBuilder::default();
    let mut pos = 0;
    let mut anon_layer_seq = 0usize;
    let empty_conditions: Arc<[RuleCondition]> = Arc::from([]);
    parse_rule_list(
        input,
        &tokens,
        &mut pos,
        profile,
        &empty_conditions,
        None,
        0,
        &mut anon_layer_seq,
        &mut builder,
    )?;
    Ok(builder.sheet)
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
    conditions: &Arc<[RuleCondition]>,
    layer: Option<&Arc<str>>,
    depth: usize,
    anon_layer_seq: &mut usize,
    out: &mut SheetBuilder,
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
                    let mq = parse_media_query_list(prelude.trim_ascii(), profile)?;
                    let next = extend_conditions(conditions, RuleCondition::Media(mq));
                    let mut sub_pos = 0;
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        anon_layer_seq,
                        out,
                    )?;
                }
                "container" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@container` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let cq = parse_container_query(prelude.trim_ascii(), profile)?;
                    let next = extend_conditions(conditions, RuleCondition::Container(cq));
                    let mut sub_pos = 0;
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        anon_layer_seq,
                        out,
                    )?;
                }
                "supports" => {
                    let Some(block) = block else {
                        return Err(ParseError::new(
                            "`@supports` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let sup = parse_supports_condition(prelude.trim_ascii(), profile)?;
                    let next = extend_conditions(conditions, RuleCondition::Supports(sup));
                    let mut sub_pos = 0;
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        anon_layer_seq,
                        out,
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
                    let next = extend_conditions(conditions, RuleCondition::StartingStyle);
                    let mut sub_pos = 0;
                    parse_rule_list(
                        src,
                        block,
                        &mut sub_pos,
                        profile,
                        &next,
                        layer,
                        depth + 1,
                        anon_layer_seq,
                        out,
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
                    let kf =
                        parse_keyframes_block(src, kf_name, block, at_offset, &|stop_block| {
                            // ADR-0074：`@keyframes` 内声明不标 `!important`。
                            let decls =
                                parse_declaration_list(src, stop_block, DeclListMode::Keyframes)?;
                            Ok(decls
                                .into_iter()
                                .map(|d| (d.property, d.raw_value, d.value))
                                .collect())
                        })?;
                    out.push_rule(
                        ParsedRule::Keyframes {
                            rule: kf,
                            conditions: Arc::clone(conditions),
                        },
                        at_offset,
                    )?;
                }
                "property" => {
                    let Some(block) = block else {
                        if profile == SelectorProfile::FullCascade {
                            continue;
                        }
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
                            if profile == SelectorProfile::FullCascade {
                                continue;
                            }
                            return Err(ParseError::new(
                                "`@property` requires a single `--custom-property` identifier",
                                at_offset,
                            ));
                        }
                    };
                    match parse_property_block(src, prop_name, block, at_offset, profile) {
                        Ok(rule) => {
                            out.push_rule(
                                ParsedRule::Property {
                                    rule,
                                    conditions: Arc::clone(conditions),
                                    layer: layer.cloned(),
                                },
                                at_offset,
                            )?;
                        }
                        Err(_) if profile == SelectorProfile::FullCascade => {
                            // CSS Properties & Values 1：非法 `@property` 仅忽略该规则，不中止样式表。
                        }
                        Err(err) => return Err(err),
                    }
                }
                "layer" if profile == SelectorProfile::FullCascade => {
                    let trimmed_prelude = trim_ws(prelude_tokens);
                    if let Some(block) = block {
                        let child = if trimmed_prelude.is_empty() {
                            *anon_layer_seq += 1;
                            // 具名段均经 `escape_css_ident` 转义括号与 `#`，未转义的 `(anonymous#N)`
                            // 永不与任何具名 `@layer` 碰撞，同时保证匿名块独立于父层与无层规则。
                            format!("(anonymous#{})", *anon_layer_seq)
                        } else {
                            let parsed = parse_layer_names(trimmed_prelude, at_offset)?;
                            if parsed.len() != 1 {
                                return Err(ParseError::new(
                                    "`@layer` block accepts at most one layer name",
                                    at_offset,
                                ));
                            }
                            parsed.into_iter().next().expect("checked length 1")
                        };
                        let qualified = qualify_layer_name(layer, &child, at_offset)?;
                        out.record_layer(&qualified, conditions, at_offset)?;
                        let mut sub_pos = 0;
                        parse_rule_list(
                            src,
                            block,
                            &mut sub_pos,
                            profile,
                            conditions,
                            Some(&qualified),
                            depth + 1,
                            anon_layer_seq,
                            out,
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
                            let ln = qualify_layer_name(layer, &child, at_offset)?;
                            out.record_layer(&ln, conditions, at_offset)?;
                        }
                    }
                }
                other => {
                    let suggestion = match profile {
                        SelectorProfile::FullCascade => {
                            "supported at-rules are `@media`, `@container`, `@supports`, \
                             `@starting-style`, `@keyframes`, `@property`, and `@layer`"
                        }
                        SelectorProfile::Restricted => {
                            "supported at-rules are `@media`, `@container`, `@supports`, \
                             `@starting-style`, `@keyframes`, and `@property`"
                        }
                    };
                    return Err(ParseError::new(
                        format!("unsupported at-rule `@{other}`"),
                        at_offset,
                    )
                    .with_suggestion(suggestion));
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
        let raw_selector = parse_selector_list(selector_text.trim_ascii(), profile)?;
        let selector = if profile == SelectorProfile::FullCascade {
            desugar_top_level_nesting(raw_selector, &mut out.remaining_nesting_nodes, rule_start)?
        } else {
            raw_selector
        };
        if profile == SelectorProfile::FullCascade {
            if let Some(live) = live_selector_list(&selector) {
                out.record_hooks(&live);
            }
            parse_style_block_with_nesting(
                src,
                block,
                Some(selector),
                conditions,
                layer,
                depth + 1,
                anon_layer_seq,
                out,
            )?;
        } else {
            out.record_hooks(&selector);
            let declarations = parse_declaration_list(src, block, DeclListMode::Style)?;
            out.push_rule(
                ParsedRule::Style {
                    selector,
                    declarations,
                    conditions: Arc::clone(conditions),
                    layer: layer.cloned(),
                },
                rule_start,
            )?;
        }
    }
    Ok(())
}

/// 在 `FullCascade` 下解析可能含嵌套 at-rule / 嵌套选择器的样式规则体（按 CSS Nesting Level 1 展开）。
/// `selector` 始终携带完整展开后的父选择器链（即使含空 `:is()` 也保留中间选择器特异性），
/// 供更深层 `:not(&)` / `:is(&, …)` 使用；实际产出规则与 `hooks` 仅使用经 [`live_selector_list`]
/// 过滤后的非空活分支，保证外部可见的 [`SelectorList`] 始终非空且不泄漏死分支。
#[allow(clippy::too_many_arguments)]
fn parse_style_block_with_nesting(
    src: &str,
    block: &[SpannedToken],
    selector: Option<SelectorList>,
    conditions: &Arc<[RuleCondition]>,
    layer: Option<&Arc<str>>,
    depth: usize,
    anon_layer_seq: &mut usize,
    out: &mut SheetBuilder,
) -> Result<(), ParseError> {
    if depth > MAX_BLOCK_DEPTH {
        return Err(ParseError::new(
            "nested style rule exceeds maximum depth",
            block.first().map_or(0, |t| t.span.offset),
        ));
    }
    let emittable = selector.as_ref().and_then(live_selector_list);
    let sel_cost = selector.as_ref().map_or(0, count_selector_list_nodes);
    let mut own_decl_tokens = Vec::new();
    let mut emitted_any = false;
    let flush_own_decls = |own_tokens: &mut Vec<SpannedToken>,
                           emitted: &mut bool,
                           builder: &mut SheetBuilder|
     -> Result<(), ParseError> {
        if own_tokens.is_empty() {
            return Ok(());
        }
        let decl_offset = own_tokens[0].span.offset;
        let declarations = parse_declaration_list(src, own_tokens, DeclListMode::StyleFullCascade)?;
        own_tokens.clear();
        if !declarations.is_empty()
            && let Some(ref sel) = emittable
        {
            if *emitted {
                spend_sheet_nesting_budget(
                    &mut builder.remaining_nesting_nodes,
                    sel_cost,
                    decl_offset,
                )?;
            }
            builder.push_rule(
                ParsedRule::Style {
                    selector: sel.clone(),
                    declarations,
                    conditions: Arc::clone(conditions),
                    layer: layer.cloned(),
                },
                decl_offset,
            )?;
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
        // 嵌套分组 at-rule（`@media`/`@container`/`@supports`/`@starting-style`/`@layer`）：
        // 继承外层选择器并叠加条件或层；先刷出之前累积的声明以保持严格源码顺序。
        if let CssToken::AtKeyword(name) = &block[pos].token {
            flush_own_decls(&mut own_decl_tokens, &mut emitted_any, out)?;
            let at_offset = block[pos].span.offset;
            let lower = name.to_ascii_lowercase();
            pos += 1;
            let (pt, prelude, at_block) = take_prelude_and_block(src, block, &mut pos, at_offset)?;
            if lower == "layer" {
                let Some(at_block) = at_block else {
                    // CSS Nesting 1：样式规则体内的声明式 `@layer a, b;` 语句不是嵌套分组规则，按规范忽略。
                    continue;
                };
                let trimmed_prelude = trim_ws(pt);
                let child = if trimmed_prelude.is_empty() {
                    *anon_layer_seq += 1;
                    format!("(anonymous#{})", *anon_layer_seq)
                } else {
                    let parsed = parse_layer_names(trimmed_prelude, at_offset)?;
                    if parsed.len() != 1 {
                        return Err(ParseError::new(
                            "`@layer` block accepts at most one layer name",
                            at_offset,
                        ));
                    }
                    parsed.into_iter().next().expect("checked length 1")
                };
                let qualified = qualify_layer_name(layer, &child, at_offset)?;
                out.record_layer(&qualified, conditions, at_offset)?;
                if selector.is_some() {
                    spend_sheet_nesting_budget(
                        &mut out.remaining_nesting_nodes,
                        sel_cost,
                        at_offset,
                    )?;
                }
                let before_rules = out.sheet.rules.len();
                parse_style_block_with_nesting(
                    src,
                    at_block,
                    selector.clone(),
                    conditions,
                    Some(&qualified),
                    depth + 1,
                    anon_layer_seq,
                    out,
                )?;
                if out.sheet.rules.len() > before_rules {
                    emitted_any = true;
                }
                continue;
            }
            let Some(at_block) = at_block else {
                return Err(ParseError::new(
                    format!("unsupported nested at-rule `@{lower}` without a block"),
                    at_offset,
                )
                .with_suggestion(
                    "nested at-rules inside a style block must be `@media`, `@container`, `@supports`, `@starting-style`, or `@layer` with a `{ … }` block",
                ));
            };
            let cond = match lower.as_str() {
                "media" => RuleCondition::Media(parse_media_query_list(
                    prelude.trim_ascii(),
                    SelectorProfile::FullCascade,
                )?),
                "container" => RuleCondition::Container(parse_container_query(
                    prelude.trim_ascii(),
                    SelectorProfile::FullCascade,
                )?),
                "supports" => RuleCondition::Supports(parse_supports_condition(
                    prelude.trim_ascii(),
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
                        "nested at-rules inside a style block must be `@media`, `@container`, `@supports`, `@starting-style`, or `@layer`",
                    ));
                }
            };
            let next = extend_conditions(conditions, cond);
            if selector.is_some() {
                spend_sheet_nesting_budget(&mut out.remaining_nesting_nodes, sel_cost, at_offset)?;
            }
            let before_rules = out.sheet.rules.len();
            parse_style_block_with_nesting(
                src,
                at_block,
                selector.clone(),
                &next,
                layer,
                depth + 1,
                anon_layer_seq,
                out,
            )?;
            if out.sheet.rules.len() > before_rules {
                emitted_any = true;
            }
            continue;
        }
        let item_start = pos;
        let is_custom_decl = is_raw_decl_start(&block[item_start..], DeclListMode::Style);
        let mut delim_stack: Vec<DelimKind> = Vec::new();
        let mut saw_brace = false;
        while pos < block.len() {
            if matches!(block[pos].token, CssToken::LeftBrace)
                && delim_stack.is_empty()
                && !is_custom_decl
            {
                saw_brace = true;
                break;
            }
            if matches!(block[pos].token, CssToken::Semicolon) && delim_stack.is_empty() {
                pos += 1;
                break;
            }
            // 对常规声明流与自定义属性统一使用配对栈（含 `var(--x, {color:red;})` 中的内嵌 `{}`），
            // 避免未配对括号干扰语句边界判断。
            let _ = step_delim(&mut delim_stack, &block[pos].token);
            pos += 1;
        }
        if saw_brace {
            flush_own_decls(&mut own_decl_tokens, &mut emitted_any, out)?;
            let mut nested_pos = item_start;
            let nested_offset = block[item_start].span.offset;
            let (_pt, nested_sel_text, nested_block) =
                take_prelude_and_block(src, block, &mut nested_pos, nested_offset)?;
            pos = nested_pos;
            if let Some(nested_block) = nested_block {
                let raw_nested_sel = parse_nested_selector_list(nested_sel_text.trim_ascii())?;
                let empty_parent = SelectorList {
                    selectors: Vec::new(),
                };
                let parent_sel = selector.as_ref().unwrap_or(&empty_parent);
                let composed_sel = desugar_nested_selector_list(
                    parent_sel,
                    &raw_nested_sel,
                    &mut out.remaining_nesting_nodes,
                    nested_offset,
                )?;
                let before_rules = out.sheet.rules.len();
                if let Some(composed_sel) = composed_sel {
                    if let Some(live) = live_selector_list(&composed_sel) {
                        out.record_hooks(&live);
                    }
                    parse_style_block_with_nesting(
                        src,
                        nested_block,
                        Some(composed_sel),
                        conditions,
                        layer,
                        depth + 1,
                        anon_layer_seq,
                        out,
                    )?;
                } else {
                    parse_style_block_with_nesting(
                        src,
                        nested_block,
                        None,
                        conditions,
                        layer,
                        depth + 1,
                        anon_layer_seq,
                        out,
                    )?;
                }
                if out.sheet.rules.len() > before_rules {
                    emitted_any = true;
                }
            }
        } else {
            own_decl_tokens.extend_from_slice(&block[item_start..pos]);
        }
    }
    flush_own_decls(&mut own_decl_tokens, &mut emitted_any, out)?;
    if !emitted_any && let Some(sel) = emittable {
        let rule_offset = block.first().map_or(0, |t| t.span.offset);
        out.push_rule(
            ParsedRule::Style {
                selector: sel,
                declarations: Vec::new(),
                conditions: Arc::clone(conditions),
                layer: layer.cloned(),
            },
            rule_offset,
        )?;
    }
    Ok(())
}

fn parse_property_block(
    src: &str,
    name: &str,
    block: &[SpannedToken],
    offset: usize,
    profile: SelectorProfile,
) -> Result<PropertyRule, ParseError> {
    let decls = parse_declaration_list(src, block, DeclListMode::PropertyRule)?;
    let mut rule = PropertyRule {
        name: name.to_owned(),
        syntax: None,
        inherits: None,
        initial_value: None,
    };
    let tolerant = profile == SelectorProfile::FullCascade;
    for decl in decls {
        match decl.property.as_str() {
            "syntax" => match &decl.value {
                CssValue::String(s) => rule.syntax = Some(s.clone()),
                _ if tolerant => {}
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
                _ if tolerant => {}
                _ => {
                    return Err(ParseError::new(
                        "`@property` `inherits` descriptor must be `true` or `false`",
                        offset,
                    ));
                }
            },
            "initial-value" => rule.initial_value = Some(decl.raw_value),
            _ if tolerant => {}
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
        let trimmed_syntax = syntax.trim_ascii();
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
                .is_none_or(|v| v.trim_ascii().is_empty());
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
                if name.len() > MAX_LAYER_NAME_BYTES {
                    return Err(ParseError::new(
                        format!(
                            "`@layer` qualified name exceeds maximum byte length ({MAX_LAYER_NAME_BYTES})"
                        ),
                        tok.span.offset,
                    ));
                }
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

/// 判断词法切片是否以可承载任意 `<declaration-value>`（含顶层 `{ ... }`）的声明头部开头：
/// 自定义属性 `--ident :` 或 `@property` 规则内的 `initial-value :`。
fn is_raw_decl_start(tokens: &[SpannedToken], mode: DeclListMode) -> bool {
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
    let allows_raw = (name.starts_with("--") && name.len() > 2)
        || (mode == DeclListMode::PropertyRule && name.eq_ignore_ascii_case("initial-value"));
    if !allows_raw {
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

fn parse_declaration_list(
    src: &str,
    tokens: &[SpannedToken],
    mode: DeclListMode,
) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut stmt_is_raw = is_raw_decl_start(tokens, mode);
    let mut stack: Vec<(DelimKind, usize)> = Vec::new();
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
                    stack.push((DelimKind::Paren, tokens[idx].span.offset));
                }
                CssToken::LeftBracket => {
                    if stack.len() >= MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS declaration nesting exceeds maximum depth",
                            tokens[idx].span.offset,
                        ));
                    }
                    stack.push((DelimKind::Bracket, tokens[idx].span.offset));
                }
                CssToken::LeftBrace => {
                    // 自定义属性、`@property initial-value` 与函数/括号内部（如 `var(--x, {color:red;})`）
                    // 允许配对 `{ ... }` 块；仅当标准属性在顶层出现 `{` 时按非法嵌套规则拒绝。
                    if stmt_is_raw || !stack.is_empty() {
                        if stack.len() >= MAX_VALUE_DEPTH {
                            return Err(ParseError::new(
                                "CSS declaration nesting exceeds maximum depth",
                                tokens[idx].span.offset,
                            ));
                        }
                        stack.push((DelimKind::Brace, tokens[idx].span.offset));
                    } else {
                        return Err(ParseError::new(
                            "nested rules are not allowed inside a declaration block",
                            tokens[idx].span.offset,
                        ));
                    }
                }
                CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                    let (expected, ch) = match tokens[idx].token {
                        CssToken::RightParen => (DelimKind::Paren, ')'),
                        CssToken::RightBracket => (DelimKind::Bracket, ']'),
                        CssToken::RightBrace => (DelimKind::Brace, '}'),
                        _ => unreachable!(),
                    };
                    if stack.pop().map(|(k, _)| k) != Some(expected) {
                        return Err(ParseError::new(
                            format!("unexpected `{ch}` in declaration value"),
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
        stmt_is_raw = is_raw_decl_start(tokens.get(start..).unwrap_or(&[]), mode);
        let Some(first_non_ws) = raw_slice
            .iter()
            .position(|t| !matches!(t.token, CssToken::Whitespace))
        else {
            continue;
        };
        // 保留尾部空白供自定义属性区分 `--x:;`（空）与 `--x: ;`（单空格记号）。
        match parse_single_declaration(src, &raw_slice[first_non_ws..], mode) {
            Ok(decl) => out.push(decl),
            Err(err)
                if mode == DeclListMode::StyleFullCascade && is_recoverable_subst_error(&err) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(out)
}

fn parse_single_declaration(
    src: &str,
    tokens: &[SpannedToken],
    mode: DeclListMode,
) -> Result<ParsedDeclaration, ParseError> {
    let allow_important = matches!(mode, DeclListMode::Style | DeclListMode::StyleFullCascade);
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
    let allow_raw_value = property.starts_with("--")
        || (mode == DeclListMode::PropertyRule && property == "initial-value");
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
    if value_tokens.is_empty() && !allow_raw_value {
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
    let is_property_initial_value =
        mode == DeclListMode::PropertyRule && property == "initial-value";
    if is_property_initial_value {
        // CSS Properties & Values Level 1：`@property` 的 `initial-value` 必须计算独立，禁止包含 `var()`/`attr()`，
        // 同时允许合法任意 `<declaration-value>` 记号流。
        validate_declaration_value_tokens(value_tokens, 0, false)?;
    } else if allow_raw_value {
        // 自定义属性始终按 `<declaration-value>` 递归校验嵌套 `var()` 与 `attr()` 语法。
        validate_declaration_value_tokens(value_tokens, 0, true)?;
    }
    let has_full_cascade_subst =
        mode == DeclListMode::StyleFullCascade && tokens_contain_var_or_attr(value_tokens);
    let mut value = match parse_value_tokens(value_tokens) {
        Ok(v) => v,
        Err(_) if allow_raw_value => {
            CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens))
        }
        Err(_) if has_full_cascade_subst => {
            // CSS Variables 1 / Values 5：含合法 `var()`/`attr()` 的标准属性在解析期保留原始记号流，
            // 推迟至替换完成后再执行完整属性语法校验。
            validate_declaration_value_tokens(value_tokens, 0, true)?;
            CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens))
        }
        Err(err) => return Err(err),
    };
    if !allow_raw_value
        && matches!(
            &value,
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } if items.iter().any(|item| matches!(item, CssValue::Empty))
        )
    {
        if has_full_cascade_subst {
            validate_declaration_value_tokens(value_tokens, 0, true)?;
            value = CssValue::RawTokens(crate::at_rule::render_tokens_raw(value_tokens));
        } else {
            return Err(ParseError::new(
                format!("empty comma-separated item in `{property}` value"),
                prop_span.offset,
            ));
        }
    }
    Ok(ParsedDeclaration {
        property,
        raw_value,
        value,
        important,
    })
}

type PreludeAndBlock<'a> = (&'a [SpannedToken], &'a str, Option<&'a [SpannedToken]>);

pub(crate) fn take_prelude_and_block<'a>(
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
    let slice = slice_source_ref(src, tokens).trim_ascii();
    if slice.contains('\0') {
        slice.replace('\0', "\u{FFFD}")
    } else {
        slice.to_owned()
    }
}

fn slice_source_ref<'a>(src: &'a str, tokens: &[SpannedToken]) -> &'a str {
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return "";
    };
    let start = first.span.offset;
    let end = last.span.offset + last.span.len;
    src.get(start..end).unwrap_or("")
}

pub(crate) fn trim_ws(tokens: &[SpannedToken]) -> &[SpannedToken] {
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

pub(crate) fn skip_ws_and_semis(tokens: &[SpannedToken], pos: &mut usize) {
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
