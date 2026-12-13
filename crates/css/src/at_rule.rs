//! 本模块解析的六种受支持 at-rule 的结构化 AST 与解析器。
//!
//! 本模块覆盖作者面与 S01 接受的六种 at-rule：`@media`、`@container`、`@supports`、
//! `@starting-style`、`@keyframes`、`@property`（ADR-0073 / ADR-0076）；`FullCascade`
//! 参考档下的 `@layer` 声明与块由 `parser` 模块解析。
//! `@media` 与 `@container` 的查询条件保持符号值（含 `rem` 与单位），不读取主题
//! 或环境；`@supports` 提供展开期静态求值入口。

use crate::at_rule_container_style::parse_style_query_condition;
pub use crate::at_rule_container_style::{StyleCondition, StyleFeature};
use crate::at_rule_supports::parse_supports_root;
use crate::lexer::{CssToken, ParseError, SpannedToken, tokenize};
use crate::selector::SelectorProfile;
use crate::value::{CssValue, parse_value_tokens};

pub use crate::at_rule_tokens::escape_css_ident;
pub(crate) use crate::at_rule_tokens::{
    find_top_level_colon, has_top_level_range_op, parse_range_feature, render_tokens_raw, skip_ws,
    split_commas, take_paren, trim_ws,
};

/// 范围比较运算符（供 `@media` / `@container` 范围查询）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RangeOp {
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `=`
    Eq,
}

/// 媒体类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaType {
    /// `all`
    All,
    /// `screen`
    Screen,
    /// `print`
    Print,
    /// 其它有效 CSS Media Queries 4 媒体类型（如 `speech` 或未知媒体类型，仅 `FullCascade` 接受；
    /// 桌面视口下恒不匹配，但 `not speech` 可匹配）。
    Other,
}

/// `@media` 特征条件。
#[derive(Clone, Debug, PartialEq)]
pub enum MediaFeature {
    /// 宽度比较（覆盖 `min-width` / `max-width` / `width >= …` / `width < …`）。
    Width {
        /// 比较运算符。
        op: RangeOp,
        /// 长度值（保留符号单位，如 `48rem`、`640px`）。
        value: CssValue,
    },
    /// 高度比较。
    Height {
        /// 比较运算符。
        op: RangeOp,
        /// 长度值。
        value: CssValue,
    },
    /// `aspect-ratio` 比较（`min-aspect-ratio` / `max-aspect-ratio` / `aspect-ratio > 1`，仅 `FullCascade` 接受）。
    AspectRatio {
        /// 比较运算符。
        op: RangeOp,
        /// 比例或数值。
        value: CssValue,
    },
    /// `orientation: portrait | landscape`。
    Orientation(String),
    /// `prefers-color-scheme: light | dark`。
    PrefersColorScheme(String),
    /// `prefers-reduced-motion: no-preference | reduce`。
    PrefersReducedMotion(String),
    /// `prefers-contrast: no-preference | more | less | custom`。
    PrefersContrast(String),
    /// `forced-colors: none | active`。
    ForcedColors(String),
    /// `pointer: none | coarse | fine`。
    Pointer(String),
    /// `any-pointer: none | coarse | fine`。
    AnyPointer(String),
    /// `hover: none | hover`。
    Hover(String),
    /// `any-hover: none | hover`。
    AnyHover(String),
    /// 其它仅在完整级联语料中出现的媒体特性（如 `scripting`、`inverted-colors`）。
    Other {
        /// 特性名。
        name: String,
        /// 可选取值。
        value: Option<CssValue>,
    },
}

/// `@media` 布尔条件表达式（对齐 CSS Media Queries Level 4 `<media-condition>`）。
pub enum MediaCondition {
    /// 单个媒体特性（`width >= 48rem`、`prefers-color-scheme: dark` 等）。
    Feature(MediaFeature),
    /// `not <cond>`。
    Not(Box<MediaCondition>),
    /// 同一层级由 `and` 连接的合取条件。
    And(Vec<MediaCondition>),
    /// 同一层级由 `or` 连接的析取条件。
    Or(Vec<MediaCondition>),
}

/// 单条 `@media` 查询（可带 `not`、媒体类型与布尔条件树）。
///
/// 顶层前导 `not` 统一仅由 `negated` 记录，`condition` 不再重复包裹顶层 `MediaCondition::Not`；
/// 整条查询求值语义固定为 `(media_type_matches && condition_matches) ^ negated`。
/// 括号内 `(not (...))` 与 `<media-type> and not (...)` 的内层取反仍以 `MediaCondition::Not` 表达。
#[derive(Clone, Debug, PartialEq)]
pub struct MediaQuery {
    /// 是否以顶层 `not` 取反整条查询（同时覆盖 `not screen and (...)` 与 `not (...)`）。
    pub negated: bool,
    /// 可选媒体类型。
    pub media_type: Option<MediaType>,
    /// 查询条件中全部叶子特性（按前序遍历扁平列出，供能力门禁与静态扫描使用）。
    pub features: Vec<MediaFeature>,
    /// 保留内层 `not`/`and`/`or` 与括号优先级的结构化布尔条件树（纯媒体类型查询为 `None`）。
    pub condition: Option<MediaCondition>,
}

/// 逗号分隔的 `@media` 查询列表（任一命中即生效）。
#[derive(Clone, Debug, PartialEq)]
pub struct MediaQueryList {
    /// 查询分支。
    pub queries: Vec<MediaQuery>,
}

/// `@container` 尺寸条件。
#[derive(Clone, Debug, PartialEq)]
pub enum ContainerFeature {
    /// `width` / `inline-size` 比较（`min-width` / `max-width` / `width >= 30rem`）。
    InlineSize {
        /// 比较运算符。
        op: RangeOp,
        /// 长度值。
        value: CssValue,
    },
    /// `height` / `block-size` 比较。
    BlockSize {
        /// 比较运算符。
        op: RangeOp,
        /// 长度值。
        value: CssValue,
    },
    /// `orientation: portrait | landscape`（仅 `FullCascade` 接受）。
    Orientation(String),
    /// `aspect-ratio` 比较（`min-aspect-ratio` / `max-aspect-ratio` / `aspect-ratio > 1`，仅 `FullCascade` 接受）。
    AspectRatio {
        /// 比较运算符。
        op: RangeOp,
        /// 比例或数值。
        value: CssValue,
    },
    /// 布尔容器尺寸特征（如 `(width)`、`(inline-size)`、`(height)`、`(block-size)`、
    /// `(aspect-ratio)`、`(orientation)`，仅 `FullCascade` 接受）。
    Boolean(String),
    /// 自定义属性或布尔组合样式查询 `style(...)`（仅 `FullCascade` 接受）。
    Style(StyleCondition),
    /// 其它查询特征（如 `scroll-state(...)` 或未知函数；本引擎无滚动状态源，按 CSS Containment 3 求值为无匹配）。
    Other(String),
}

/// `@container` 布尔条件表达式（对齐 CSS Containment Level 3 `<container-condition>`）。
pub enum ContainerCondition {
    /// 单个容器尺寸或扩展特征（`width >= 30rem`、`style(...)` 等）。
    Feature(ContainerFeature),
    /// `not <cond>`。
    Not(Box<ContainerCondition>),
    /// 同一层级由 `and` 连接的合取条件。
    And(Vec<ContainerCondition>),
    /// 同一层级由 `or` 连接的析取条件。
    Or(Vec<ContainerCondition>),
}

/// `@container` 查询。
///
/// 顶层前导 `not`（`not (...)` 或 `<name> not (...)`）统一仅由 `negated` 记录，
/// `condition` 不再重复包裹顶层 `ContainerCondition::Not`；整条查询求值语义固定为
/// `container_name_matches && (condition_matches ^ negated)`。
/// 括号内 `(not (...))` 的内层取反仍以 `ContainerCondition::Not` 表达。
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerQuery {
    /// 可选具名容器名。
    pub name: Option<String>,
    /// 是否以顶层 `not` 对条件部分整体取反（`not (...)` / `<name> not (...)`）。
    pub negated: bool,
    /// 查询条件中全部叶子尺寸/扩展特征（按前序遍历扁平列出）。
    pub features: Vec<ContainerFeature>,
    /// 保留内层 `not`/`and`/`or` 与括号优先级的结构化布尔条件树（仅具名查询在 `FullCascade` 下为 `None`）。
    pub condition: Option<ContainerCondition>,
}

/// `@supports` 布尔条件 AST。
pub enum SupportsCondition {
    /// `(property: value)` 声明支持检查。
    Declaration {
        /// 属性名。
        property: String,
        /// 原始值文本。
        value: String,
    },
    /// `selector(...)` 选择器支持检查。
    Selector(String),
    /// CSS Conditional Rules `<general-enclosed>`（未知函数或无法按声明/条件解析的括号分组，
    /// 仅 `FullCascade` 接受，二值求值恒为 `false`）。
    GeneralEnclosed,
    /// `not <cond>`
    Not(Box<SupportsCondition>),
    /// `<lhs> and <rhs>`
    And(Box<SupportsCondition>, Box<SupportsCondition>),
    /// `<lhs> or <rhs>`
    Or(Box<SupportsCondition>, Box<SupportsCondition>),
}

/// `@property` 规则解析结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyRule {
    /// 自定义属性名（必须以 `--` 开头）。
    pub name: String,
    /// `syntax` 描述字符串（例如 `"*"`、`"<length>"`）。
    pub syntax: Option<String>,
    /// `inherits` 布尔值。
    pub inherits: Option<bool>,
    /// `initial-value` 原始值文本。
    pub initial_value: Option<String>,
}

/// 单个 `@keyframes` 规则允许的最大关键帧停点数量。
pub const MAX_KEYFRAME_STOPS: usize = 512;

/// 单个关键帧停点选择器列表允许的最大偏移数量（如 `0%, 1%, ...`）。
pub const MAX_KEYFRAME_OFFSETS_PER_STOP: usize = 64;

/// 单个 `@keyframes` 规则累计允许的最大声明条数。
pub const MAX_KEYFRAME_DECLS_PER_RULE: usize = 4_096;

/// 单个限定 `@layer` 名称允许的最大字节长度（含嵌套 `.` 前缀）。
pub const MAX_LAYER_NAME_BYTES: usize = 1_024;

/// 单张样式表允许的最大顶层/展开后规则条数。
pub const MAX_PARSED_RULES_PER_SHEET: usize = 65_536;

/// `@keyframes` 中的单个关键帧停点。
#[derive(Clone, Debug, PartialEq)]
pub struct KeyframeStop {
    /// 停点选择器（`0.0` 对应 `from`，`100.0` 对应 `to`）。
    pub offsets: Vec<f64>,
    /// 该停点上的声明列表（不允许 `!important`）。
    pub declarations: Vec<(String, String, CssValue)>,
}

/// `@keyframes` 规则。
#[derive(Clone, Debug, PartialEq)]
pub struct KeyframesRule {
    /// 动画名。
    pub name: String,
    /// 关键帧停点列表。
    pub stops: Vec<KeyframeStop>,
}

/// 单条 `@media` 逗号分隔查询列表允许的最大媒体查询条目数，防止超长 `@media` 前奏放大内存。
pub const MAX_MEDIA_QUERIES_PER_LIST: usize = 64;

/// 解析 `@keyframes` 规则体并施加停点数、单停点偏移数与总声明数上限，防止多偏移声明放大 OOM。
pub(crate) fn parse_keyframes_block(
    src: &str,
    name: &str,
    block: &[SpannedToken],
    at_offset: usize,
    profile: SelectorProfile,
    parse_stop_decls: &impl Fn(&[SpannedToken]) -> Result<Vec<(String, String, CssValue)>, ParseError>,
) -> Result<KeyframesRule, ParseError> {
    let tolerant = profile == SelectorProfile::FullCascade;
    let mut stops = Vec::new();
    let mut seen_stops = 0usize;
    let mut total_decls = 0usize;
    let mut pos = 0;
    while pos < block.len() {
        skip_ws(block, &mut pos);
        if pos >= block.len() {
            break;
        }
        if seen_stops >= MAX_KEYFRAME_STOPS {
            return Err(ParseError::new(
                format!("`@keyframes` exceeds maximum stop count ({MAX_KEYFRAME_STOPS})"),
                block[pos].span.offset,
            ));
        }
        seen_stops += 1;
        let stop_offset = block[pos].span.offset;
        if matches!(block[pos].token, CssToken::AtKeyword(_)) {
            if !tolerant {
                return Err(ParseError::new(
                    "at-rules are not allowed inside `@keyframes`",
                    stop_offset,
                ));
            }
            pos += 1;
            match crate::parser::take_prelude_and_block(
                src,
                block,
                &mut pos,
                stop_offset,
                true,
                crate::parser::PreludeMode::AtRule,
            ) {
                Ok(_) => continue,
                Err(err) if !crate::parser_decls::is_hard_parse_limit_error(&err) => break,
                Err(err) => return Err(err),
            }
        }
        let (stop_tokens, _sel_text, stop_block) = match crate::parser::take_prelude_and_block(
            src,
            block,
            &mut pos,
            stop_offset,
            tolerant,
            crate::parser::PreludeMode::QualifiedRule,
        ) {
            Ok(parsed) => parsed,
            Err(err) if tolerant && !crate::parser_decls::is_hard_parse_limit_error(&err) => {
                break;
            }
            Err(err) => return Err(err),
        };
        let Some(stop_block) = stop_block else {
            if tolerant {
                continue;
            }
            return Err(ParseError::new(
                "expected `{ … }` block after keyframe stop selector",
                stop_offset,
            ));
        };
        let offsets = match parse_keyframe_offsets(stop_tokens, stop_offset) {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => {
                if tolerant {
                    continue;
                }
                return Err(ParseError::new("empty keyframe stop", at_offset));
            }
            Err(err) if tolerant && !crate::parser_decls::is_hard_parse_limit_error(&err) => {
                continue;
            }
            Err(err) => return Err(err),
        };
        let declarations = parse_stop_decls(stop_block)?;
        total_decls = total_decls.saturating_add(declarations.len());
        if total_decls > MAX_KEYFRAME_DECLS_PER_RULE {
            return Err(ParseError::new(
                format!(
                    "`@keyframes` exceeds maximum total declaration count ({MAX_KEYFRAME_DECLS_PER_RULE})"
                ),
                stop_offset,
            ));
        }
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
        if offsets.len() >= MAX_KEYFRAME_OFFSETS_PER_STOP {
            return Err(ParseError::new(
                format!(
                    "keyframe stop exceeds maximum offset count ({MAX_KEYFRAME_OFFSETS_PER_STOP})"
                ),
                offset,
            ));
        }
        let trimmed = crate::parser::trim_ws(segment);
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

/// 解析 `@media` 前奏。
///
/// # Errors
///
/// 媒体类型或特性语法非法、或受限档位遇到不支持的特性时返回 [`ParseError`]。
pub fn parse_media_query_list(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<MediaQueryList, ParseError> {
    let tokens = tokenize(prelude)?;
    let groups = split_commas(&tokens)?;
    if groups.len() > MAX_MEDIA_QUERIES_PER_LIST {
        return Err(ParseError::new(
            format!(
                "`@media` query list exceeds maximum item count ({MAX_MEDIA_QUERIES_PER_LIST})"
            ),
            0,
        ));
    }
    let mut queries = Vec::with_capacity(groups.len());
    for group in groups {
        queries.push(parse_single_media_query(group, profile)?);
    }
    Ok(MediaQueryList { queries })
}

/// 解析 `@container` 前奏。
///
/// # Errors
///
/// 查询语法非法或缺少条件括号时返回 [`ParseError`]。
pub fn parse_container_query(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<ContainerQuery, ParseError> {
    let tokens = tokenize(prelude)?;
    let trimmed = trim_ws(&tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new(
            "`@container` requires a query condition",
            0,
        ));
    }
    let mut pos = 0;
    let mut name = None;
    let mut negated = false;
    if let Some(SpannedToken {
        token: CssToken::Ident(ident),
        span,
    }) = trimmed.get(pos)
    {
        let lower = ident.to_ascii_lowercase();
        if lower == "not" {
            negated = true;
            pos += 1;
        } else if matches!(
            lower.as_str(),
            "none"
                | "and"
                | "or"
                | "default"
                | "initial"
                | "inherit"
                | "unset"
                | "revert"
                | "revert-layer"
        ) {
            return Err(ParseError::new(
                format!("reserved keyword `{ident}` cannot be used as an `@container` name"),
                span.offset,
            ));
        } else {
            name = Some(ident.clone());
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if let Some(SpannedToken {
                token: CssToken::Ident(kw),
                ..
            }) = trimmed.get(pos)
                && kw.eq_ignore_ascii_case("not")
            {
                negated = true;
                pos += 1;
            }
        }
    }
    let mut features = Vec::new();
    let mut ops = 0usize;
    skip_ws(trimmed, &mut pos);
    let cond = if negated {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "`@container` must contain at least one size condition",
                0,
            ));
        }
        let inner_cond = parse_container_in_parens(
            prelude,
            trimmed,
            &mut pos,
            profile,
            &mut features,
            0,
            &mut ops,
        )?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(ParseError::new(
                "`not (...)` in `@container` cannot be followed by `and`/`or` without outer parentheses",
                extra.span.offset,
            ));
        }
        Some(inner_cond)
    } else if pos >= trimmed.len() {
        if name.is_some() && profile == SelectorProfile::FullCascade {
            None
        } else {
            return Err(ParseError::new(
                "`@container` must contain at least one size condition",
                0,
            ));
        }
    } else {
        Some(parse_container_condition_chain(
            prelude,
            &trimmed[pos..],
            profile,
            &mut features,
            0,
            &mut ops,
        )?)
    };
    if cond.is_some() && features.is_empty() {
        return Err(ParseError::new(
            "`@container` must contain at least one size condition",
            0,
        ));
    }
    Ok(ContainerQuery {
        name,
        negated,
        features,
        condition: cond,
    })
}

/// 解析 `@supports` 条件前奏。
///
/// 按 CSS Conditional Rules Level 3/4：`selector(...)` 中的未知选择器不在解析期报错，
/// 而是留到静态求值阶段返回 `false`；`FullCascade` 档位下还接受 `<general-enclosed>`
/// （静态求值为 `false`），`Restricted` 档位继续严格报错。
///
/// # Errors
///
/// 语法非法、无括号混用 `and`/`or` 或括号不匹配时返回 [`ParseError`]。
pub fn parse_supports_condition(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<SupportsCondition, ParseError> {
    let tokens = tokenize(prelude)?;
    let mut pos = 0;
    let cond = parse_supports_root(&tokens, &mut pos, profile)?;
    skip_ws(&tokens, &mut pos);
    if let Some(tok) = tokens.get(pos) {
        return Err(ParseError::new(
            format!("unexpected token `{:?}` in `@supports`", tok.token),
            tok.span.offset,
        ));
    }
    Ok(cond)
}

fn parse_single_media_query(
    tokens: &[SpannedToken],
    profile: SelectorProfile,
) -> Result<MediaQuery, ParseError> {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `@media` query", 0));
    }
    let mut pos = 0;
    let mut negated = false;
    let mut media_type = None;
    let mut features = Vec::new();

    let mut has_only = false;
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.get(pos)
    {
        if kw.eq_ignore_ascii_case("not") {
            negated = true;
            pos += 1;
            skip_ws(trimmed, &mut pos);
        } else if kw.eq_ignore_ascii_case("only") {
            has_only = true;
            pos += 1;
            skip_ws(trimmed, &mut pos);
        }
    }

    if let Some(SpannedToken {
        token: CssToken::Ident(ident),
        span,
    }) = trimmed.get(pos)
    {
        match ident.to_ascii_lowercase().as_str() {
            "all" => {
                media_type = Some(MediaType::All);
                pos += 1;
            }
            "screen" => {
                media_type = Some(MediaType::Screen);
                pos += 1;
            }
            "print" => {
                media_type = Some(MediaType::Print);
                pos += 1;
            }
            other
                if profile == SelectorProfile::FullCascade
                    && !matches!(other, "only" | "not" | "and" | "or" | "layer") =>
            {
                media_type = Some(MediaType::Other);
                pos += 1;
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@media` type `{other}`"),
                    span.offset,
                )
                .with_suggestion(
                    "use `screen`, `print`, `all`, or a parenthesized feature query",
                ));
            }
        }
    } else if has_only {
        return Err(ParseError::new(
            "`only` in `@media` must be followed by a media type",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }

    skip_ws(trimmed, &mut pos);
    let condition = if media_type.is_some() {
        if pos >= trimmed.len() {
            None
        } else if let Some(SpannedToken {
            token: CssToken::Ident(kw),
            ..
        }) = trimmed.get(pos)
            && kw.eq_ignore_ascii_case("and")
        {
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(ParseError::new(
                    "trailing `and` without feature in `@media`",
                    trimmed.last().map_or(0, |t| t.span.offset),
                ));
            }
            // CSS Media Queries Level 4: `<media-type> and <media-condition-without-or>`，
            // 允许单个 `not <media-in-parens>` 或 `and` 链，禁止顶层无括号 `or`。
            if let Some(SpannedToken {
                token: CssToken::Ident(not_kw),
                ..
            }) = trimmed.get(pos)
                && not_kw.eq_ignore_ascii_case("not")
            {
                pos += 1;
                skip_ws(trimmed, &mut pos);
                let Some(tok) = trimmed.get(pos) else {
                    return Err(ParseError::new(
                        "expected `(...)` feature after `not` in `@media`",
                        trimmed.last().map_or(0, |t| t.span.offset),
                    ));
                };
                if !matches!(tok.token, CssToken::LeftParen) {
                    return Err(ParseError::new(
                        "expected `(...)` feature in `@media`",
                        tok.span.offset,
                    ));
                }
                let open = tok.span.offset;
                pos += 1;
                let inner = take_paren(trimmed, &mut pos, open)?;
                let mut ops = 0usize;
                let inner_cond =
                    parse_media_paren_depth(inner, profile, &mut features, 0, &mut ops)?;
                skip_ws(trimmed, &mut pos);
                if let Some(extra) = trimmed.get(pos) {
                    return Err(ParseError::new(
                        "`not (...)` in `@media` cannot be followed by `and`/`or` without outer parentheses",
                        extra.span.offset,
                    ));
                }
                Some(MediaCondition::Not(Box::new(inner_cond)))
            } else {
                let mut ops = 0usize;
                Some(parse_media_condition_chain(
                    &trimmed[pos..],
                    profile,
                    &mut features,
                    false,
                    0,
                    &mut ops,
                )?)
            }
        } else {
            return Err(ParseError::new(
                "expected `and` before next `@media` feature",
                trimmed[pos].span.offset,
            ));
        }
    } else if negated {
        let Some(tok) = trimmed.get(pos) else {
            return Err(ParseError::new(
                "incomplete `@media` query: expected a media type or `(...)` condition",
                trimmed.first().map_or(0, |t| t.span.offset),
            ));
        };
        if !matches!(tok.token, CssToken::LeftParen) {
            return Err(ParseError::new(
                "expected `(...)` feature in `@media`",
                tok.span.offset,
            ));
        }
        let open = tok.span.offset;
        pos += 1;
        let inner = take_paren(trimmed, &mut pos, open)?;
        let mut ops = 0usize;
        let inner_cond = parse_media_paren_depth(inner, profile, &mut features, 0, &mut ops)?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(ParseError::new(
                "`not (...)` in `@media` cannot be followed by `and`/`or` without outer parentheses",
                extra.span.offset,
            ));
        }
        Some(inner_cond)
    } else {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "incomplete `@media` query: expected a media type or `(...)` condition",
                trimmed.first().map_or(0, |t| t.span.offset),
            ));
        }
        let mut ops = 0usize;
        Some(parse_media_condition_chain(
            &trimmed[pos..],
            profile,
            &mut features,
            true,
            0,
            &mut ops,
        )?)
    };

    if media_type.is_none() && features.is_empty() {
        return Err(ParseError::new(
            "incomplete `@media` query: expected a media type or `(...)` condition",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }

    Ok(MediaQuery {
        negated,
        media_type,
        features,
        condition,
    })
}

/// 条件查询（`@media`/`@container`/`@supports`）允许的最大递归嵌套深度。
pub const MAX_QUERY_DEPTH: usize = 32;

pub(crate) const MAX_CONDITION_OPS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoolCombinator {
    And,
    Or,
}

fn parse_media_condition_chain(
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    features: &mut Vec<MediaFeature>,
    allow_or: bool,
    depth: usize,
    ops: &mut usize,
) -> Result<MediaCondition, ParseError> {
    let trimmed = trim_ws(tokens);
    let mut pos = 0;
    let mut items = Vec::new();
    let mut combinator: Option<BoolCombinator> = None;

    while pos < trimmed.len() {
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            break;
        }
        if !items.is_empty() {
            let Some(SpannedToken {
                token: CssToken::Ident(kw),
                span,
            }) = trimmed.get(pos)
            else {
                return Err(ParseError::new(
                    "expected `and` or `or` between `@media` conditions",
                    trimmed[pos].span.offset,
                ));
            };
            let next_op = if kw.eq_ignore_ascii_case("and") {
                BoolCombinator::And
            } else if kw.eq_ignore_ascii_case("or") {
                if !allow_or {
                    return Err(ParseError::new(
                        "`or` cannot follow a `@media` type without outer parentheses",
                        span.offset,
                    ));
                }
                BoolCombinator::Or
            } else {
                return Err(ParseError::new(
                    "expected `and` or `or` between `@media` conditions",
                    span.offset,
                ));
            };
            if let Some(prev) = combinator
                && prev != next_op
            {
                return Err(ParseError::new(
                    "cannot mix `and` and `or` in `@media` without parentheses",
                    span.offset,
                ));
            }
            combinator = Some(next_op);
            *ops += 1;
            if *ops > MAX_CONDITION_OPS {
                return Err(ParseError::new(
                    "`@media` condition exceeds maximum operator count",
                    span.offset,
                ));
            }
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(ParseError::new(
                    "trailing `and`/`or` without feature in `@media`",
                    span.offset,
                ));
            }
        }
        if matches!(trimmed[pos].token, CssToken::LeftParen) {
            let open = trimmed[pos].span.offset;
            pos += 1;
            let inner = take_paren(trimmed, &mut pos, open)?;
            items.push(parse_media_paren_depth(
                inner, profile, features, depth, ops,
            )?);
        } else {
            return Err(ParseError::new(
                "expected `(...)` feature in `@media`",
                trimmed[pos].span.offset,
            ));
        }
    }

    if items.is_empty() {
        return Err(ParseError::new(
            "expected `(...)` feature in `@media`",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }
    if items.len() == 1 {
        Ok(items.pop().unwrap())
    } else if combinator == Some(BoolCombinator::Or) {
        Ok(MediaCondition::Or(items))
    } else {
        Ok(MediaCondition::And(items))
    }
}

fn parse_media_paren_depth(
    inner: &[SpannedToken],
    profile: SelectorProfile,
    out: &mut Vec<MediaFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<MediaCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@media` condition nesting exceeds maximum depth",
            inner.first().map_or(0, |t| t.span.offset),
        ));
    }
    let trimmed = trim_ws(inner);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `()` in `@media`", 0));
    }
    // 支持括号内 `(not (...))` 取反条件。
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.first()
        && kw.eq_ignore_ascii_case("not")
        && trimmed.len() > 1
    {
        let mut pos = 1;
        skip_ws(trimmed, &mut pos);
        if matches!(
            trimmed.get(pos).map(|t| &t.token),
            Some(CssToken::LeftParen)
        ) {
            let open = trimmed[pos].span.offset;
            pos += 1;
            let sub = take_paren(trimmed, &mut pos, open)?;
            let inner_cond = parse_media_paren_depth(sub, profile, out, depth + 1, ops)?;
            skip_ws(trimmed, &mut pos);
            if let Some(extra) = trimmed.get(pos) {
                return Err(ParseError::new(
                    "unexpected token after `not (...)` inside `@media` group",
                    extra.span.offset,
                ));
            }
            return Ok(MediaCondition::Not(Box::new(inner_cond)));
        }
    }
    // 支持嵌套 `((width >= 40rem) and (width < 64rem))` / `((width > 100px) or (height > 200px))`
    if matches!(trimmed[0].token, CssToken::LeftParen) {
        return parse_media_condition_chain(trimmed, profile, out, true, depth + 1, ops);
    }

    // 传统 `feature: value` 语法
    if let Some(colon_idx) = find_top_level_colon(trimmed) {
        let left = trim_ws(&trimmed[..colon_idx]);
        let right = trim_ws(&trimmed[colon_idx + 1..]);
        let [
            SpannedToken {
                token: CssToken::Ident(name),
                span,
            },
        ] = left
        else {
            return Err(ParseError::new(
                "expected single media feature name before `:`",
                0,
            ));
        };
        if right.is_empty() {
            return Err(ParseError::new(
                format!("missing value for `@media` feature `{name}`"),
                span.offset,
            ));
        }
        let lower = name.to_ascii_lowercase();
        let val = parse_value_tokens(right)?;
        let feat = match lower.as_str() {
            "min-width" => MediaFeature::Width {
                op: RangeOp::Ge,
                value: val,
            },
            "max-width" => MediaFeature::Width {
                op: RangeOp::Le,
                value: val,
            },
            "width" => MediaFeature::Width {
                op: RangeOp::Eq,
                value: val,
            },
            "min-height" => MediaFeature::Height {
                op: RangeOp::Ge,
                value: val,
            },
            "max-height" => MediaFeature::Height {
                op: RangeOp::Le,
                value: val,
            },
            "height" => MediaFeature::Height {
                op: RangeOp::Eq,
                value: val,
            },
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            "min-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "orientation" => MediaFeature::Orientation(expect_ident_value(&val, span.offset)?),
            "prefers-color-scheme" => {
                MediaFeature::PrefersColorScheme(expect_ident_value(&val, span.offset)?)
            }
            "prefers-reduced-motion" => {
                MediaFeature::PrefersReducedMotion(expect_ident_value(&val, span.offset)?)
            }
            "prefers-contrast" => {
                MediaFeature::PrefersContrast(expect_ident_value(&val, span.offset)?)
            }
            "forced-colors" => MediaFeature::ForcedColors(expect_ident_value(&val, span.offset)?),
            "pointer" => MediaFeature::Pointer(expect_ident_value(&val, span.offset)?),
            "any-pointer" => MediaFeature::AnyPointer(expect_ident_value(&val, span.offset)?),
            "hover" => MediaFeature::Hover(expect_ident_value(&val, span.offset)?),
            "any-hover" => MediaFeature::AnyHover(expect_ident_value(&val, span.offset)?),
            other => {
                if profile == SelectorProfile::Restricted {
                    return Err(ParseError::new(
                        format!("unsupported `@media` feature `{other}`"),
                        span.offset,
                    ));
                }
                MediaFeature::Other {
                    name: other.to_owned(),
                    value: Some(val),
                }
            }
        };
        out.push(feat.clone());
        return Ok(MediaCondition::Feature(feat));
    }

    // `FullCascade` 参考档位支持 CSS Media Queries 4 布尔媒体特性（如 `@media (hover)`、`@media (prefers-reduced-motion)`）。
    if profile == SelectorProfile::FullCascade
        && let [
            SpannedToken {
                token: CssToken::Ident(name),
                ..
            },
        ] = trimmed
        && !name.eq_ignore_ascii_case("not")
        && !name.eq_ignore_ascii_case("and")
        && !name.eq_ignore_ascii_case("or")
    {
        let feat = MediaFeature::Other {
            name: name.to_ascii_lowercase(),
            value: None,
        };
        out.push(feat.clone());
        return Ok(MediaCondition::Feature(feat));
    }

    // CSS Media Queries Level 4 范围语法：`width >= 48rem` 或 `40rem <= width < 64rem`
    let mut range_conds = Vec::new();
    parse_range_feature(trimmed, |axis, op, value, offset| {
        let feat = match axis {
            "width" => MediaFeature::Width { op, value },
            "height" => MediaFeature::Height { op, value },
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                MediaFeature::AspectRatio { op, value }
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@media` range feature `{other}`"),
                    offset,
                ));
            }
        };
        out.push(feat.clone());
        range_conds.push(MediaCondition::Feature(feat));
        Ok(())
    })?;
    if range_conds.len() == 1 {
        Ok(range_conds.pop().unwrap())
    } else {
        Ok(MediaCondition::And(range_conds))
    }
}

fn parse_container_in_parens(
    src: &str,
    trimmed: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    features: &mut Vec<ContainerFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<ContainerCondition, ParseError> {
    if matches!(trimmed[*pos].token, CssToken::LeftParen) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        parse_container_paren_depth(src, inner, profile, features, depth, ops)
    } else if let CssToken::Function(fn_name) = &trimmed[*pos].token {
        let open = trimmed[*pos].span.offset;
        let fn_name = fn_name.clone();
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        if profile == SelectorProfile::Restricted {
            return Err(ParseError::new(
                format!("unsupported `@container` function `{fn_name}(…)`"),
                open,
            )
            .with_suggestion("use inline-size range conditions such as `(width >= 30rem)`"));
        }
        let feat = if fn_name.eq_ignore_ascii_case("style") {
            ContainerFeature::Style(parse_style_query_condition(src, inner, depth + 1, ops)?)
        } else {
            ContainerFeature::Other(fn_name.to_ascii_lowercase())
        };
        features.push(feat.clone());
        Ok(ContainerCondition::Feature(feat))
    } else {
        Err(ParseError::new(
            "expected `(...)` condition in `@container`",
            trimmed[*pos].span.offset,
        ))
    }
}

fn parse_container_condition_chain(
    src: &str,
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    features: &mut Vec<ContainerFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<ContainerCondition, ParseError> {
    let trimmed = trim_ws(tokens);
    let mut pos = 0;
    let mut items = Vec::new();
    let mut combinator: Option<BoolCombinator> = None;

    while pos < trimmed.len() {
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            break;
        }
        if !items.is_empty() {
            let Some(SpannedToken {
                token: CssToken::Ident(kw),
                span,
            }) = trimmed.get(pos)
            else {
                return Err(ParseError::new(
                    "expected `and` or `or` between `@container` conditions",
                    trimmed[pos].span.offset,
                ));
            };
            let next_op = if kw.eq_ignore_ascii_case("and") {
                BoolCombinator::And
            } else if kw.eq_ignore_ascii_case("or") {
                BoolCombinator::Or
            } else {
                return Err(ParseError::new(
                    "expected `and` or `or` between `@container` conditions",
                    span.offset,
                ));
            };
            if let Some(prev) = combinator
                && prev != next_op
            {
                return Err(ParseError::new(
                    "cannot mix `and` and `or` in `@container` without parentheses",
                    span.offset,
                ));
            }
            combinator = Some(next_op);
            *ops += 1;
            if *ops > MAX_CONDITION_OPS {
                return Err(ParseError::new(
                    "`@container` condition exceeds maximum operator count",
                    span.offset,
                ));
            }
            pos += 1;
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                return Err(ParseError::new(
                    "trailing `and`/`or` without condition in `@container`",
                    span.offset,
                ));
            }
        }
        items.push(parse_container_in_parens(
            src, trimmed, &mut pos, profile, features, depth, ops,
        )?);
    }

    if items.is_empty() {
        return Err(ParseError::new(
            "`@container` must contain at least one size condition",
            trimmed.first().map_or(0, |t| t.span.offset),
        ));
    }
    if items.len() == 1 {
        Ok(items.pop().unwrap())
    } else if combinator == Some(BoolCombinator::Or) {
        Ok(ContainerCondition::Or(items))
    } else {
        Ok(ContainerCondition::And(items))
    }
}

fn parse_container_paren_depth(
    src: &str,
    inner: &[SpannedToken],
    profile: SelectorProfile,
    out: &mut Vec<ContainerFeature>,
    depth: usize,
    ops: &mut usize,
) -> Result<ContainerCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@container` condition nesting exceeds maximum depth",
            inner.first().map_or(0, |t| t.span.offset),
        ));
    }
    let trimmed = trim_ws(inner);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `()` in `@container`", 0));
    }
    if let Some(SpannedToken {
        token: CssToken::Ident(kw),
        ..
    }) = trimmed.first()
        && kw.eq_ignore_ascii_case("not")
        && trimmed.len() > 1
    {
        let mut pos = 1;
        skip_ws(trimmed, &mut pos);
        if matches!(
            trimmed.get(pos).map(|t| &t.token),
            Some(CssToken::LeftParen | CssToken::Function(_))
        ) {
            let inner_cond =
                parse_container_in_parens(src, trimmed, &mut pos, profile, out, depth + 1, ops)?;
            skip_ws(trimmed, &mut pos);
            if let Some(extra) = trimmed.get(pos) {
                return Err(ParseError::new(
                    "unexpected token after `not (...)` inside `@container` group",
                    extra.span.offset,
                ));
            }
            return Ok(ContainerCondition::Not(Box::new(inner_cond)));
        }
    }
    if matches!(trimmed[0].token, CssToken::LeftParen)
        || (matches!(trimmed[0].token, CssToken::Function(_)) && !has_top_level_range_op(trimmed))
    {
        return parse_container_condition_chain(src, trimmed, profile, out, depth + 1, ops);
    }
    if let Some(colon_idx) = find_top_level_colon(trimmed) {
        let left = trim_ws(&trimmed[..colon_idx]);
        let right = trim_ws(&trimmed[colon_idx + 1..]);
        let [
            SpannedToken {
                token: CssToken::Ident(name),
                span,
            },
        ] = left
        else {
            return Err(ParseError::new(
                "expected single container feature name before `:`",
                0,
            ));
        };
        if right.is_empty() {
            return Err(ParseError::new(
                format!("missing value for `@container` feature `{name}`"),
                span.offset,
            ));
        }
        let val = parse_value_tokens(right)?;
        let feat = match name.to_ascii_lowercase().as_str() {
            "min-width" | "min-inline-size" => ContainerFeature::InlineSize {
                op: RangeOp::Ge,
                value: val,
            },
            "max-width" | "max-inline-size" => ContainerFeature::InlineSize {
                op: RangeOp::Le,
                value: val,
            },
            "width" | "inline-size" => ContainerFeature::InlineSize {
                op: RangeOp::Eq,
                value: val,
            },
            "min-height" | "min-block-size" => ContainerFeature::BlockSize {
                op: RangeOp::Ge,
                value: val,
            },
            "max-height" | "max-block-size" => ContainerFeature::BlockSize {
                op: RangeOp::Le,
                value: val,
            },
            "height" | "block-size" => ContainerFeature::BlockSize {
                op: RangeOp::Eq,
                value: val,
            },
            "orientation" if profile == SelectorProfile::FullCascade => {
                ContainerFeature::Orientation(expect_ident_value(&val, span.offset)?)
            }
            "min-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                ContainerFeature::AspectRatio {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                ContainerFeature::AspectRatio {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                ContainerFeature::AspectRatio {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@container` feature `{other}`"),
                    span.offset,
                ));
            }
        };
        out.push(feat.clone());
        return Ok(ContainerCondition::Feature(feat));
    }
    if profile == SelectorProfile::FullCascade
        && let [
            SpannedToken {
                token: CssToken::Ident(name),
                ..
            },
        ] = trimmed
    {
        let lower = name.to_ascii_lowercase();
        if !matches!(lower.as_str(), "not" | "and" | "or") {
            let feat = ContainerFeature::Boolean(lower);
            out.push(feat.clone());
            return Ok(ContainerCondition::Feature(feat));
        }
    }
    let mut range_conds = Vec::new();
    parse_range_feature(trimmed, |axis, op, value, offset| {
        let feat = match axis {
            "width" | "inline-size" => ContainerFeature::InlineSize { op, value },
            "height" | "block-size" => ContainerFeature::BlockSize { op, value },
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                ContainerFeature::AspectRatio { op, value }
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported `@container` range feature `{other}`"),
                    offset,
                ));
            }
        };
        out.push(feat.clone());
        range_conds.push(ContainerCondition::Feature(feat));
        Ok(())
    })?;
    if range_conds.len() == 1 {
        Ok(range_conds.pop().unwrap())
    } else {
        Ok(ContainerCondition::And(range_conds))
    }
}

fn expect_ident_value(val: &CssValue, offset: usize) -> Result<String, ParseError> {
    match val {
        CssValue::Ident(s) => Ok(s.to_ascii_lowercase()),
        _ => Err(ParseError::new(
            "expected keyword value in media feature",
            offset,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{ParsedRule, RuleCondition, parse_stylesheet};

    #[test]
    fn at_rule_descriptors_properties_and_container_functions_normalize_ascii_case() {
        let sheet = parse_stylesheet(
            r#"
            @PROPERTY --x { SYNTAX: "*"; INHERITS: TRUE; INITIAL-VALUE: 10px; }
            @MEDIA (MIN-WIDTH: 40rem) { .a { color: red; } }
            @SUPPORTS (DISPLAY: flex) { .b { display: flex; } }
            @CONTAINER STYLE(--a: 1) { .c { color: blue; } }
            "#,
            SelectorProfile::FullCascade,
        )
        .expect("uppercase CSS at-rules and descriptors must parse cleanly");

        assert_eq!(sheet.rules.len(), 4);
        assert!(matches!(
            &sheet.rules[0],
            ParsedRule::Property { rule: prop, .. }
                if prop.name == "--x"
                    && prop.syntax.as_deref() == Some("*")
                    && prop.inherits == Some(true)
                    && prop.initial_value.as_deref() == Some("10px")
        ));
        let ParsedRule::Style { conditions, .. } = &sheet.rules[2] else {
            panic!("expected style rule under @supports");
        };
        let [cond] = conditions.as_ref() else {
            panic!("expected single @supports condition");
        };
        let RuleCondition::Supports(condition) = cond.as_ref() else {
            panic!("expected single @supports condition");
        };
        assert_eq!(
            condition,
            &SupportsCondition::Declaration {
                property: "display".to_owned(),
                value: "flex".to_owned(),
            }
        );
        assert!(condition.evaluate(&|p, v| p == "display" && v == "flex", &|_| false));

        // 自定义属性名在 `@supports` 中保持大小写敏感。
        let custom_cond = parse_supports_condition("(--MyVar: 1)", SelectorProfile::Restricted)
            .expect("custom property in @supports");
        assert_eq!(
            custom_cond,
            SupportsCondition::Declaration {
                property: "--MyVar".to_owned(),
                value: " 1".to_owned(),
            }
        );

        let ParsedRule::Style { conditions, .. } = &sheet.rules[3] else {
            panic!("expected style rule under @container");
        };
        let [cond] = conditions.as_ref() else {
            panic!("expected single @container condition");
        };
        let RuleCondition::Container(query) = cond.as_ref() else {
            panic!("expected single @container condition");
        };
        assert_eq!(
            query.condition,
            Some(ContainerCondition::Feature(ContainerFeature::Style(
                StyleCondition::Feature(StyleFeature::CustomProp {
                    name: "--a".to_owned(),
                    value: Some("1".to_owned()),
                })
            )))
        );
    }
}
