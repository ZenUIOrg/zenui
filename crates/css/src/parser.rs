//! 统一 CSS 样式表与 inline `style` 文本解析器。
//!
//! `style="…"` 文本、样式表文本以及 `css!` 块（经 [`crate::lexer::tokens_to_css`] 还原）
//! 统一解析为同一套 [`ParsedDeclaration`] / [`ParsedRule`] / [`ParsedSheet`]。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::at_rule::{
    ContainerQueryList, KeyframesRule, MAX_LAYER_NAME_BYTES, MAX_PARSED_RULES_PER_SHEET,
    MediaQueryList, PropertyRule, SupportsCondition, layer_name_budget_bytes,
    parse_container_query_list, parse_keyframes_block, parse_media_query_list,
    parse_supports_condition,
};
use crate::at_rule_media::parse_media_query_tokens_full_cascade;
use crate::lexer::{
    CssToken, DelimKind, MacroToken, ParseError, SpannedToken, step_delim, tokenize,
    tokenize_tolerant, tokens_to_css,
};
pub use crate::parser_decls::is_hard_resource_limit_error;
use crate::parser_decls::{
    DeclListMode, is_hard_budget_error, is_hard_parse_limit_error, is_raw_decl_start,
    parse_declaration_list, parse_property_block,
    parse_property_descriptors_full_cascade as parse_property_descs_impl,
    parse_property_descriptors_strict as parse_property_descs_strict_impl,
    parse_single_lowered_declaration as parse_single_lowered_decl_impl,
    parse_single_lowered_declaration_strict as parse_single_lowered_decl_strict_impl,
    slice_source_ref,
};
pub use crate::parser_nesting::desugar_top_level_selector;
use crate::parser_nesting::{
    MAX_STYLESHEET_DESUGARED_SELECTOR_NODES, count_selector_list_nodes,
    desugar_nested_selector_list, desugar_top_level_nesting, live_selector_list,
    spend_sheet_nesting_budget,
};
use crate::selector::{
    SelectorList, SelectorProfile, parse_nested_selector_list_tokens, parse_selector_list_tokens,
};
use crate::value::CssValue;

/// 样式表嵌套块（`@media`/`@container`/`@supports`/`@layer`/嵌套规则）允许的最大深度。
pub const MAX_BLOCK_DEPTH: usize = 32;

/// 附着在样式规则上的外层条件（`@media`、`@container`、`@supports`、`@starting-style`）。
#[derive(Clone, Debug, PartialEq)]
pub enum RuleCondition {
    /// `@media …`
    Media(MediaQueryList),
    /// `@container …`
    Container(ContainerQueryList),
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
        /// 包围本规则的条件链（由外到内，块内规则与嵌套子块共享单节点 `Arc` 零深拷贝放大）。
        conditions: Arc<[Arc<RuleCondition>]>,
        /// 若规则位于 `@layer` 块中（仅 `FullCascade`），记录限定层名（块内规则共享 `Arc<str>`）；
        /// 匿名 `@layer { … }` 分配互不冲突的合成段 `(anonymous#N)`，与外层父层及无层规则区分。
        layer: Option<Arc<str>>,
    },
    /// `@keyframes` 关键帧定义（保留包围它的条件链与可选 `@layer` 层名，供展开期 `@supports` 静态裁剪与跨层解析）。
    Keyframes {
        /// 关键帧规则体。
        rule: KeyframesRule,
        /// 包围本定义的条件链（由外到内）。
        conditions: Arc<[Arc<RuleCondition>]>,
        /// 若定义位于 `@layer` 块中（仅 `FullCascade`），记录限定层名。
        layer: Option<Arc<str>>,
    },
    /// `@property` 自定义属性登记（保留包围它的条件链与可选 `@layer` 层名）。
    Property {
        /// 自定义属性规则体。
        rule: PropertyRule,
        /// 包围本登记的条件链（由外到内）。
        conditions: Arc<[Arc<RuleCondition>]>,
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
    /// 包围本层声明的文档级条件链（仅保留 `Media` 与 `Supports`，由外到内，共享 `Arc` 切片）。
    pub conditions: Arc<[Arc<RuleCondition>]>,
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

#[derive(Default)]
struct LayerDeclSeen {
    unconditional: bool,
    cond_slice_ptrs: HashSet<usize>,
}

struct SheetBuilder {
    sheet: ParsedSheet,
    seen_hooks: HashSet<String>,
    seen_layers: HashSet<String>,
    seen_layer_decls: HashMap<String, LayerDeclSeen>,
    remaining_nesting_nodes: usize,
}

impl Default for SheetBuilder {
    fn default() -> Self {
        Self {
            sheet: ParsedSheet::default(),
            seen_hooks: HashSet::new(),
            seen_layers: HashSet::new(),
            seen_layer_decls: HashMap::new(),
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
        doc_conditions: &Arc<[Arc<RuleCondition>]>,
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
        let seen = self.seen_layer_decls.entry(name.to_owned()).or_default();
        if seen.unconditional {
            return Ok(());
        }
        if doc_conditions.is_empty() {
            seen.unconditional = true;
        } else {
            let ptr = Arc::as_ptr(doc_conditions) as *const () as usize;
            if !seen.cond_slice_ptrs.insert(ptr) {
                return Ok(());
            }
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
            conditions: Arc::clone(doc_conditions),
        });
        Ok(())
    }
}

fn qualify_layer_name(
    parent: Option<&Arc<str>>,
    child: &str,
    offset: usize,
) -> Result<Arc<str>, ParseError> {
    let child_budget = layer_name_budget_bytes(child);
    let total_budget = parent.map_or(child_budget, |p| {
        layer_name_budget_bytes(p)
            .saturating_add(1)
            .saturating_add(child_budget)
    });
    if total_budget > MAX_LAYER_NAME_BYTES {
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

fn extend_conditions(
    base: &Arc<[Arc<RuleCondition>]>,
    cond: Arc<RuleCondition>,
) -> Arc<[Arc<RuleCondition>]> {
    let mut next = Vec::with_capacity(base.len() + 1);
    next.extend(base.iter().map(Arc::clone));
    next.push(cond);
    Arc::from(next)
}

#[derive(Clone)]
struct ConditionScope {
    all: Arc<[Arc<RuleCondition>]>,
    doc: Arc<[Arc<RuleCondition>]>,
}

impl ConditionScope {
    fn empty() -> Self {
        let empty: Arc<[Arc<RuleCondition>]> = Arc::from([]);
        Self {
            all: Arc::clone(&empty),
            doc: empty,
        }
    }

    fn push(&self, cond: RuleCondition) -> Self {
        let is_doc = matches!(cond, RuleCondition::Media(_) | RuleCondition::Supports(_));
        let shared = Arc::new(cond);
        let all = extend_conditions(&self.all, Arc::clone(&shared));
        let doc = if is_doc {
            extend_conditions(&self.doc, shared)
        } else {
            Arc::clone(&self.doc)
        };
        Self { all, doc }
    }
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

/// 按 `FullCascade` CSS Syntax 3 单声明容错语义解析 inline `style="…"` 声明列表：
/// 畸形声明、孤立闭括号与非法块值仅丢弃当前声明而不中止其余合法声明，
/// 硬资源/深度上限与未闭合块仍显式返回错误。
///
/// # Errors
///
/// 词法非法、未闭合括号/字符串或嵌套超限时返回 [`ParseError`]。
pub fn parse_inline_style_full_cascade(input: &str) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let tokens = tokenize_tolerant(input);
    parse_declaration_list(input, &tokens, DeclListMode::StyleFullCascade)
}

/// 按 `FullCascade` 值文法（支持标准属性含合法 `var()`/`attr()` 延迟记号流）严格解析内联声明列表：
/// 不静默丢弃词法错误、未闭合分隔符或畸形声明，供 `CapabilityMatrix::FULL_CASCADE` 单声明与内联校验使用。
///
/// # Errors
///
/// 词法非法、声明缺少 `:`、属性名非法、值语法错误或出现非法块结构时返回 [`ParseError`]。
pub fn parse_inline_style_full_cascade_strict(
    input: &str,
) -> Result<Vec<ParsedDeclaration>, ParseError> {
    let tokens = tokenize(input)?;
    parse_declaration_list(input, &tokens, DeclListMode::StyleFullCascadeStrict)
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
    let tokens = if profile == SelectorProfile::FullCascade {
        tokenize_tolerant(input)
    } else {
        tokenize(input)?
    };
    let mut builder = SheetBuilder::default();
    let mut pos = 0;
    let mut anon_layer_seq = 0usize;
    let empty_conditions = ConditionScope::empty();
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
    conditions: &ConditionScope,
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
        if profile == SelectorProfile::FullCascade && depth == 0 {
            while matches!(
                tokens.get(*pos),
                Some(SpannedToken {
                    token: CssToken::Whitespace | CssToken::Cdo | CssToken::Cdc,
                    ..
                })
            ) {
                *pos += 1;
            }
        } else {
            crate::at_rule_tokens::skip_ws(tokens, pos);
        }
        if *pos >= tokens.len() {
            break;
        }
        if let CssToken::AtKeyword(name) = &tokens[*pos].token {
            let at_offset = tokens[*pos].span.offset;
            let lower = name.to_ascii_lowercase();
            let tolerant = profile == SelectorProfile::FullCascade;
            *pos += 1;
            let (prelude_tokens, prelude, block) = match take_prelude_and_block(
                src,
                tokens,
                pos,
                at_offset,
                tolerant,
                PreludeMode::AtRule,
            ) {
                Ok(parsed) => parsed,
                Err(err) if tolerant && !is_hard_parse_limit_error(&err) => break,
                Err(err) => return Err(err),
            };
            match lower.as_str() {
                "media" => {
                    let Some(block) = block else {
                        if tolerant {
                            continue;
                        }
                        return Err(ParseError::new(
                            "`@media` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let mq = if tolerant {
                        match parse_media_query_tokens_full_cascade(prelude_tokens)? {
                            Some(mq) => mq,
                            None => continue,
                        }
                    } else {
                        parse_media_query_list(prelude, profile)?
                    };
                    let next = conditions.push(RuleCondition::Media(mq));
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
                        if tolerant {
                            continue;
                        }
                        return Err(ParseError::new(
                            "`@container` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let cq = match parse_container_query_list(prelude, profile) {
                        Ok(cq) => cq,
                        Err(err) if tolerant && !is_hard_budget_error(&err) => continue,
                        Err(err) => return Err(err),
                    };
                    let next = conditions.push(RuleCondition::Container(cq));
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
                        if tolerant {
                            continue;
                        }
                        return Err(ParseError::new(
                            "`@supports` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    let sup = match parse_supports_condition(prelude, profile) {
                        Ok(sup) => sup,
                        Err(err) if tolerant && !is_hard_budget_error(&err) => continue,
                        Err(err) => return Err(err),
                    };
                    let next = conditions.push(RuleCondition::Supports(sup));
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
                        if tolerant {
                            continue;
                        }
                        return Err(ParseError::new(
                            "`@starting-style` must have a `{ … }` block",
                            at_offset,
                        ));
                    };
                    if !trim_ws(prelude_tokens).is_empty() {
                        if tolerant {
                            continue;
                        }
                        return Err(ParseError::new(
                            "`@starting-style` does not take a prelude",
                            at_offset,
                        ));
                    }
                    let next = conditions.push(RuleCondition::StartingStyle);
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
                        if profile == SelectorProfile::FullCascade {
                            continue;
                        }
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
                                if profile == SelectorProfile::FullCascade {
                                    continue;
                                }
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
                            if profile == SelectorProfile::FullCascade {
                                continue;
                            }
                            return Err(ParseError::new(
                                "`@keyframes` requires a single identifier or string name",
                                at_offset,
                            ));
                        }
                    };
                    let kf_decl_mode = if profile == SelectorProfile::FullCascade {
                        DeclListMode::KeyframesFullCascade
                    } else {
                        DeclListMode::Keyframes
                    };
                    let kf = parse_keyframes_block(
                        src,
                        kf_name,
                        block,
                        at_offset,
                        profile,
                        &|stop_block| {
                            // ADR-0074：`@keyframes` 内声明不标 `!important`；
                            // `FullCascade` 下单条非法/`!important` 声明按规范忽略而不中止整表。
                            let decls = parse_declaration_list(src, stop_block, kf_decl_mode)?;
                            Ok(decls
                                .into_iter()
                                .map(|d| (d.property, d.raw_value, d.value))
                                .collect())
                        },
                    )?;
                    out.push_rule(
                        ParsedRule::Keyframes {
                            rule: kf,
                            conditions: Arc::clone(&conditions.all),
                            layer: layer.cloned(),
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
                                    conditions: Arc::clone(&conditions.all),
                                    layer: layer.cloned(),
                                },
                                at_offset,
                            )?;
                        }
                        Err(err)
                            if profile == SelectorProfile::FullCascade
                                && !is_hard_budget_error(&err) =>
                        {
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
                            let parsed = match parse_layer_names(trimmed_prelude, at_offset) {
                                Ok(parsed) => parsed,
                                Err(err) if !is_hard_budget_error(&err) => continue,
                                Err(err) => return Err(err),
                            };
                            if parsed.len() != 1 {
                                continue;
                            }
                            parsed.into_iter().next().expect("checked length 1")
                        };
                        let qualified = qualify_layer_name(layer, &child, at_offset)?;
                        out.record_layer(&qualified, &conditions.doc, at_offset)?;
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
                            continue;
                        }
                        let names = match parse_layer_names(trimmed_prelude, at_offset) {
                            Ok(names) => names,
                            Err(err) if !is_hard_budget_error(&err) => continue,
                            Err(err) => return Err(err),
                        };
                        for child in names {
                            let ln = qualify_layer_name(layer, &child, at_offset)?;
                            out.record_layer(&ln, &conditions.doc, at_offset)?;
                        }
                    }
                }
                other => {
                    if tolerant {
                        continue;
                    }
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
        let tolerant = profile == SelectorProfile::FullCascade;
        let (sel_tokens, selector_text, block) = match take_prelude_and_block(
            src,
            tokens,
            pos,
            rule_start,
            tolerant,
            PreludeMode::QualifiedRule,
        ) {
            Ok(parsed) => parsed,
            Err(err) if tolerant && !is_hard_parse_limit_error(&err) => break,
            Err(err) => return Err(err),
        };
        let Some(block) = block else {
            if tolerant {
                continue;
            }
            return Err(ParseError::new(
                "expected `{ … }` declaration block after selector",
                rule_start,
            ));
        };
        let raw_selector = if tolerant {
            match parse_selector_list_tokens(sel_tokens, profile) {
                Ok(sel) => sel,
                Err(err) if !is_hard_budget_error(&err) => continue,
                Err(err) => return Err(err),
            }
        } else {
            let _ = selector_text;
            parse_selector_list_tokens(sel_tokens, profile)?
        };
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
            parse_restricted_style_block(
                src,
                block,
                &selector,
                conditions,
                layer,
                depth + 1,
                rule_start,
                out,
            )?;
        }
    }
    Ok(())
}

/// 在 `Restricted` 档解析样式规则体：支持常规声明以及有界嵌套的 `@starting-style { … }`，
/// 按源码出现顺序交错刷出规则以保持与 CSS Nesting 1 一致的级联顺序，其余嵌套规则仍严格拒绝。
#[allow(clippy::too_many_arguments)]
fn parse_restricted_style_block(
    src: &str,
    block: &[SpannedToken],
    selector: &SelectorList,
    conditions: &ConditionScope,
    layer: Option<&Arc<str>>,
    depth: usize,
    rule_start: usize,
    out: &mut SheetBuilder,
) -> Result<(), ParseError> {
    if !block
        .iter()
        .any(|t| matches!(&t.token, CssToken::AtKeyword(kw) if kw.eq_ignore_ascii_case("starting-style")))
    {
        let declarations = parse_declaration_list(src, block, DeclListMode::Style)?;
        out.push_rule(
            ParsedRule::Style {
                selector: selector.clone(),
                declarations,
                conditions: Arc::clone(&conditions.all),
                layer: layer.cloned(),
            },
            rule_start,
        )?;
        return Ok(());
    }
    if depth > MAX_BLOCK_DEPTH {
        return Err(ParseError::new(
            "nested `@starting-style` exceeds maximum depth",
            block.first().map_or(rule_start, |t| t.span.offset),
        ));
    }
    let items = crate::parser_decls::split_restricted_style_block(src, block)?;
    if items.is_empty() {
        out.push_rule(
            ParsedRule::Style {
                selector: selector.clone(),
                declarations: Vec::new(),
                conditions: Arc::clone(&conditions.all),
                layer: layer.cloned(),
            },
            rule_start,
        )?;
        return Ok(());
    }
    for item in items {
        match item {
            crate::parser_decls::RestrictedStyleItem::Decls { offset, decls } => {
                out.push_rule(
                    ParsedRule::Style {
                        selector: selector.clone(),
                        declarations: decls,
                        conditions: Arc::clone(&conditions.all),
                        layer: layer.cloned(),
                    },
                    offset,
                )?;
            }
            crate::parser_decls::RestrictedStyleItem::StartingStyle {
                at_offset,
                block: at_block,
            } => {
                let next = conditions.push(RuleCondition::StartingStyle);
                parse_restricted_style_block(
                    src,
                    at_block,
                    selector,
                    &next,
                    layer,
                    depth + 1,
                    at_offset,
                    out,
                )?;
            }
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
    conditions: &ConditionScope,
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
                    conditions: Arc::clone(&conditions.all),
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
        // 先校验 prelude 有效后再刷出之前累积的声明，确保非法/未知嵌套 at-rule 按 CSS Syntax 3
        // 丢弃时不切碎宿主规则的声明块，也不会中止整张样式表。
        if let CssToken::AtKeyword(name) = &block[pos].token {
            let at_offset = block[pos].span.offset;
            let lower = name.to_ascii_lowercase();
            pos += 1;
            let (pt, prelude, at_block) = match take_prelude_and_block(
                src,
                block,
                &mut pos,
                at_offset,
                true,
                PreludeMode::AtRule,
            ) {
                Ok(parsed) => parsed,
                Err(err) if !is_hard_parse_limit_error(&err) => break,
                Err(err) => return Err(err),
            };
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
                    let parsed = match parse_layer_names(trimmed_prelude, at_offset) {
                        Ok(parsed) => parsed,
                        Err(err) if !is_hard_budget_error(&err) => continue,
                        Err(err) => return Err(err),
                    };
                    if parsed.len() != 1 {
                        continue;
                    }
                    parsed.into_iter().next().expect("checked length 1")
                };
                let qualified = qualify_layer_name(layer, &child, at_offset)?;
                flush_own_decls(&mut own_decl_tokens, &mut emitted_any, out)?;
                out.record_layer(&qualified, &conditions.doc, at_offset)?;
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
                continue;
            };
            let cond = match lower.as_str() {
                "media" => match parse_media_query_tokens_full_cascade(pt)? {
                    Some(mq) => RuleCondition::Media(mq),
                    None => continue,
                },
                "container" => {
                    match parse_container_query_list(prelude, SelectorProfile::FullCascade) {
                        Ok(cq) => RuleCondition::Container(cq),
                        Err(err) if !is_hard_budget_error(&err) => continue,
                        Err(err) => return Err(err),
                    }
                }
                "supports" => match parse_supports_condition(prelude, SelectorProfile::FullCascade)
                {
                    Ok(sup) => RuleCondition::Supports(sup),
                    Err(err) if !is_hard_budget_error(&err) => continue,
                    Err(err) => return Err(err),
                },
                "starting-style" => {
                    if !trim_ws(pt).is_empty() {
                        continue;
                    }
                    RuleCondition::StartingStyle
                }
                _ => continue,
            };
            flush_own_decls(&mut own_decl_tokens, &mut emitted_any, out)?;
            let next = conditions.push(cond);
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
            // CSS Syntax 3 / CSS Nesting 1：在样式规则体内，非自定义属性遇到顶层 `{` 即以
            // `{ … }` 结束该条项（无需尾随 `;`）；合法嵌套选择器进入嵌套展开，畸形项（如
            // `foo: { bar: 1; }`、`color:red { ... }`）在下方校验失败后整块丢弃并恢复后续声明。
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
            // 按 CSS Syntax 3 简单块匹配维护配对栈（仅栈顶匹配时弹出），避免 `( } )` 等
            // 不匹配闭括号提前清空外层括号栈而截断语句边界。
            match block[pos].token {
                CssToken::LeftParen | CssToken::Function(_) => delim_stack.push(DelimKind::Paren),
                CssToken::LeftBracket => delim_stack.push(DelimKind::Bracket),
                CssToken::LeftBrace => delim_stack.push(DelimKind::Brace),
                CssToken::RightParen if delim_stack.last() == Some(&DelimKind::Paren) => {
                    delim_stack.pop();
                }
                CssToken::RightBracket if delim_stack.last() == Some(&DelimKind::Bracket) => {
                    delim_stack.pop();
                }
                CssToken::RightBrace if delim_stack.last() == Some(&DelimKind::Brace) => {
                    delim_stack.pop();
                }
                _ => {}
            }
            pos += 1;
        }
        if saw_brace {
            let mut nested_pos = item_start;
            let nested_offset = block[item_start].span.offset;
            let (pt, _nested_sel_text, nested_block) = match take_prelude_and_block(
                src,
                block,
                &mut nested_pos,
                nested_offset,
                true,
                PreludeMode::QualifiedRule,
            ) {
                Ok(parsed) => parsed,
                Err(err) if !is_hard_parse_limit_error(&err) => break,
                Err(err) => return Err(err),
            };
            pos = nested_pos;
            if let Some(nested_block) = nested_block {
                let raw_nested_sel = match parse_nested_selector_list_tokens(pt) {
                    Ok(sel) => sel,
                    Err(err) if !is_hard_budget_error(&err) => continue,
                    Err(err) => return Err(err),
                };
                flush_own_decls(&mut own_decl_tokens, &mut emitted_any, out)?;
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
                conditions: Arc::clone(&conditions.all),
                layer: layer.cloned(),
            },
            rule_offset,
        )?;
    }
    Ok(())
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

/// 前奏扫描模式：CSS Syntax 3 仅允许 at-rule 以顶层 `;` 终止，限定规则与关键帧停点必须扫到 `{`。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreludeMode {
    /// at-rule 前奏（遇顶层 `;` 或 `{` 结束）。
    AtRule,
    /// 限定规则 / 关键帧停点前奏（顶层 `;` 归入前奏，仅遇顶层 `{` 结束）。
    QualifiedRule,
}

type PreludeAndBlock<'a> = (&'a [SpannedToken], &'a str, Option<&'a [SpannedToken]>);

pub(crate) fn take_prelude_and_block<'a>(
    src: &'a str,
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    start_offset: usize,
    tolerant: bool,
    mode: PreludeMode,
) -> Result<PreludeAndBlock<'a>, ParseError> {
    let prelude_start = *pos;
    let mut stack = Vec::new();
    let max_block_delims = MAX_BLOCK_DEPTH + crate::value::MAX_VALUE_DEPTH;
    while *pos < tokens.len() {
        if stack.is_empty() {
            match tokens[*pos].token {
                CssToken::Semicolon if mode == PreludeMode::AtRule => {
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
                    // 按 CSS Syntax 3 简单块规则追踪 `{}`/`()`/`[]` 栈，使 `( } )` 或 `[ } ]`
                    // 内部的 `}` 不会误关闭外层 `{ ... }` 块，同时施加总深度上限防 DoS。
                    let mut block_stack = vec![DelimKind::Brace];
                    while *pos < tokens.len() {
                        match tokens[*pos].token {
                            CssToken::LeftBrace => {
                                if block_stack.len() >= max_block_delims {
                                    return Err(ParseError::new(
                                        "CSS block nesting exceeds maximum depth",
                                        tokens[*pos].span.offset,
                                    ));
                                }
                                block_stack.push(DelimKind::Brace);
                            }
                            CssToken::LeftParen | CssToken::Function(_) => {
                                if block_stack.len() >= max_block_delims {
                                    return Err(ParseError::new(
                                        "CSS block nesting exceeds maximum depth",
                                        tokens[*pos].span.offset,
                                    ));
                                }
                                block_stack.push(DelimKind::Paren);
                            }
                            CssToken::LeftBracket => {
                                if block_stack.len() >= max_block_delims {
                                    return Err(ParseError::new(
                                        "CSS block nesting exceeds maximum depth",
                                        tokens[*pos].span.offset,
                                    ));
                                }
                                block_stack.push(DelimKind::Bracket);
                            }
                            CssToken::RightParen
                                if block_stack.last() == Some(&DelimKind::Paren) =>
                            {
                                block_stack.pop();
                            }
                            CssToken::RightBracket
                                if block_stack.last() == Some(&DelimKind::Bracket) =>
                            {
                                block_stack.pop();
                            }
                            CssToken::RightBrace
                                if block_stack.last() == Some(&DelimKind::Brace) =>
                            {
                                block_stack.pop();
                                if block_stack.is_empty() {
                                    let block = &tokens[body_start..*pos];
                                    *pos += 1;
                                    return Ok((prelude_tokens, prelude, Some(block)));
                                }
                            }
                            _ => {}
                        }
                        *pos += 1;
                    }
                    if tolerant {
                        // CSS Syntax Level 3：样式表在 EOF 遇到未闭合 `{` 块时自动收口，保留已解析内容。
                        return Ok((prelude_tokens, prelude, Some(&tokens[body_start..])));
                    }
                    return Err(ParseError::new("unterminated `{` block", brace_offset));
                }
                _ => {}
            }
        }
        if tolerant {
            match tokens[*pos].token {
                CssToken::LeftParen | CssToken::Function(_) => {
                    if stack.len() >= crate::value::MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS prelude nesting exceeds maximum depth",
                            tokens[*pos].span.offset,
                        ));
                    }
                    stack.push(DelimKind::Paren);
                }
                CssToken::LeftBracket => {
                    if stack.len() >= crate::value::MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS prelude nesting exceeds maximum depth",
                            tokens[*pos].span.offset,
                        ));
                    }
                    stack.push(DelimKind::Bracket);
                }
                // CSS Syntax 3：嵌套在 `()`/`[]` 内部的 `{ ... }` 简单块同样必须配对追踪，
                // 防止 `( { ) ; #leak { ... } } )` 提前闭合外层 `(` 从而走私前奏内规则。
                CssToken::LeftBrace => {
                    if stack.len() >= crate::value::MAX_VALUE_DEPTH {
                        return Err(ParseError::new(
                            "CSS prelude nesting exceeds maximum depth",
                            tokens[*pos].span.offset,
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
            step_delim(&mut stack, &tokens[*pos].token)
                .map_err(|msg| ParseError::new(msg, tokens[*pos].span.offset))?;
        }
        *pos += 1;
    }
    if tolerant && mode == PreludeMode::AtRule {
        // CSS Syntax Level 3：语句型 `@` 规则在 EOF 无 `;` 或 `{` 时按 EOF 隐式结束，
        // 交由具体规则分支决定接受（如 `@layer a, b`）或丢弃（块级/未知 `@` 规则）。
        let prelude_tokens = &tokens[prelude_start..*pos];
        let prelude = slice_source_ref(src, prelude_tokens);
        return Ok((prelude_tokens, prelude, None));
    }
    Err(ParseError::new(
        "unexpected end of CSS input before `{` or `;`",
        start_offset,
    ))
}

pub(crate) fn trim_ws(tokens: &[SpannedToken]) -> &[SpannedToken] {
    crate::lexer::trim_ws_tokens(tokens)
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

/// 解析单个 `@layer` 块名（空输入返回 `Ok(None)` 表示匿名层；合法名称返回按段转义后的限定名）。
///
/// # Errors
///
/// 词法错误、含多段逗号列表、点号非法或超出 [`MAX_LAYER_NAME_BYTES`] 时返回 [`ParseError`]。
pub fn parse_single_layer_name(params: &str) -> Result<Option<String>, ParseError> {
    let tokens = tokenize(params)?;
    let trimmed = trim_ws(&tokens);
    if trimmed.is_empty() {
        return Ok(None);
    }
    let names = parse_layer_names(trimmed, 0)?;
    if names.len() != 1 {
        return Err(ParseError::new(
            "`@layer` block accepts at most one layer name",
            0,
        ));
    }
    Ok(names.into_iter().next())
}

/// 在严格单声明边界内按 `FullCascade` 语义解析一条结构化下沉声明。
///
/// 与字符串拼接重解析不同，属性名与属性值被隔离词法化；畸形声明或注释隐藏的括号/分号返回 `Ok(None)`，
/// 不会注入额外规则或中断同批其余候选；仅硬上限错误返回 `Err`。
pub fn parse_single_lowered_declaration(
    property: &str,
    value: &str,
    force_important: bool,
) -> Result<Option<ParsedDeclaration>, ParseError> {
    parse_single_lowered_decl_impl(property, value, force_important)
}

/// 在严格单声明边界内按 `Restricted` 语义解析一条结构化下沉声明，任何畸形输入均返回显式 `Err`。
pub fn parse_single_lowered_declaration_strict(
    property: &str,
    value: &str,
    force_important: bool,
) -> Result<ParsedDeclaration, ParseError> {
    parse_single_lowered_decl_strict_impl(property, value, force_important)
}

/// 按 `FullCascade` 描述符容错语义解析结构化下沉的 `@property` 规则。
pub fn parse_property_descriptors_full_cascade(
    name: &str,
    descriptors: &[(String, String)],
) -> Result<Option<PropertyRule>, ParseError> {
    parse_property_descs_impl(name, descriptors)
}

/// 按 `Restricted` 严格语义解析结构化下沉的 `@property` 规则，任何畸形或缺失项均返回显式 `Err`。
pub fn parse_property_descriptors_strict(
    name: &str,
    descriptors: &[(String, String)],
) -> Result<PropertyRule, ParseError> {
    parse_property_descs_strict_impl(name, descriptors)
}

/// 按 CSS Syntax Level 3 EOF 恢复规则补齐孤立声明值中的未闭合字符串、未引号 `url(`、
/// 注释与定界符（`(` / `[` / `{`），并将 NUL 与尾部悬空反斜杠转义归一为 `U+FFFD`。
#[must_use]
pub fn recover_declaration_value_eof(raw: &str) -> String {
    crate::parser_decls::recover_declaration_value_eof(raw)
}

#[cfg(test)]
#[path = "parser_tests.rs"]
mod tests;
