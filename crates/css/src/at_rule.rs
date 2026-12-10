//! 本模块解析的六种受支持 at-rule 的结构化 AST 与解析器。
//!
//! 本模块覆盖作者面与 S01 接受的六种 at-rule：`@media`、`@container`、`@supports`、
//! `@starting-style`、`@keyframes`、`@property`（ADR-0073 / ADR-0076）；`FullCascade`
//! 参考档下的 `@layer` 声明与块由 `parser` 模块解析。
//! `@media` 与 `@container` 的查询条件保持符号值（含 `rem` 与单位），不读取主题
//! 或环境；`@supports` 提供展开期静态求值入口。

use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken, step_delim, tokenize};
use crate::selector::SelectorProfile;
use crate::value::{CssValue, parse_value_tokens};

pub use crate::at_rule_tokens::escape_css_ident;
pub(crate) use crate::at_rule_tokens::{render_tokens, render_tokens_raw};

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
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, PartialEq)]
pub struct MediaQuery {
    /// 是否以顶层 `not` 取反整条查询。
    pub negated: bool,
    /// 可选媒体类型。
    pub media_type: Option<MediaType>,
    /// 查询条件中全部叶子特性（按前序遍历扁平列出，供能力门禁与静态扫描使用）。
    pub features: Vec<MediaFeature>,
    /// 保留 `not`/`and`/`or` 与括号优先级的结构化布尔条件树（纯媒体类型查询为 `None`）。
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
    /// 其它查询特征（如 `style(...)`）。
    Other(String),
}

/// `@container` 布尔条件表达式（对齐 CSS Containment Level 3 `<container-condition>`）。
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerQuery {
    /// 可选具名容器名。
    pub name: Option<String>,
    /// 是否以顶层 `not` 整体取反（`not (...)`）。
    pub negated: bool,
    /// 查询条件中全部叶子尺寸/扩展特征（按前序遍历扁平列出）。
    pub features: Vec<ContainerFeature>,
    /// 保留 `not`/`and`/`or` 与括号优先级的结构化布尔条件树。
    pub condition: Option<ContainerCondition>,
}

/// `@supports` 布尔条件 AST。
#[derive(Clone, Debug, PartialEq)]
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
    /// `not <cond>`
    Not(Box<SupportsCondition>),
    /// `<lhs> and <rhs>`
    And(Box<SupportsCondition>, Box<SupportsCondition>),
    /// `<lhs> or <rhs>`
    Or(Box<SupportsCondition>, Box<SupportsCondition>),
}

impl SupportsCondition {
    /// 在展开期对 `@supports` 条件求值。
    pub fn evaluate(
        &self,
        supports_decl: &impl Fn(&str, &str) -> bool,
        supports_selector: &impl Fn(&str) -> bool,
    ) -> bool {
        match self {
            Self::Declaration { property, value } => supports_decl(property, value),
            Self::Selector(sel) => supports_selector(sel),
            Self::Not(inner) => !inner.evaluate(supports_decl, supports_selector),
            Self::And(lhs, rhs) => {
                lhs.evaluate(supports_decl, supports_selector)
                    && rhs.evaluate(supports_decl, supports_selector)
            }
            Self::Or(lhs, rhs) => {
                lhs.evaluate(supports_decl, supports_selector)
                    || rhs.evaluate(supports_decl, supports_selector)
            }
        }
    }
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
    skip_ws(trimmed, &mut pos);
    let cond = if negated {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "`@container` must contain at least one size condition",
                0,
            ));
        }
        let inner_cond = parse_container_in_parens(trimmed, &mut pos, profile, &mut features, 0)?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(ParseError::new(
                "`not (...)` in `@container` cannot be followed by `and`/`or` without outer parentheses",
                extra.span.offset,
            ));
        }
        ContainerCondition::Not(Box::new(inner_cond))
    } else {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "`@container` must contain at least one size condition",
                0,
            ));
        }
        parse_container_condition_chain(&trimmed[pos..], profile, &mut features, 0)?
    };
    if features.is_empty() {
        return Err(ParseError::new(
            "`@container` must contain at least one size condition",
            0,
        ));
    }
    Ok(ContainerQuery {
        name,
        negated,
        features,
        condition: Some(cond),
    })
}

/// 解析 `@supports` 条件前奏。
///
/// `_profile` 保留与 `@media`/`@container` 对称的签名；按 CSS Conditional Rules Level 4，
/// `selector(...)` 中的未知选择器不在解析期报错，而是留到静态求值阶段返回 `false`。
///
/// # Errors
///
/// 语法非法、无括号混用 `and`/`or` 或括号不匹配时返回 [`ParseError`]。
pub fn parse_supports_condition(
    prelude: &str,
    _profile: SelectorProfile,
) -> Result<SupportsCondition, ParseError> {
    let tokens = tokenize(prelude)?;
    let mut pos = 0;
    let cond = parse_supports_root(&tokens, &mut pos)?;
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
            // CSS Media Queries Level 4: `<media-type> and <media-condition-without-or>` 禁止顶层无括号 `or`。
            Some(parse_media_condition_chain(
                &trimmed[pos..],
                profile,
                &mut features,
                false,
                0,
            )?)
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
        let inner_cond = parse_media_paren_depth(inner, profile, &mut features, 0)?;
        skip_ws(trimmed, &mut pos);
        if let Some(extra) = trimmed.get(pos) {
            return Err(ParseError::new(
                "`not (...)` in `@media` cannot be followed by `and`/`or` without outer parentheses",
                extra.span.offset,
            ));
        }
        Some(MediaCondition::Not(Box::new(inner_cond)))
    } else {
        if pos >= trimmed.len() {
            return Err(ParseError::new(
                "incomplete `@media` query: expected a media type or `(...)` condition",
                trimmed.first().map_or(0, |t| t.span.offset),
            ));
        }
        Some(parse_media_condition_chain(
            &trimmed[pos..],
            profile,
            &mut features,
            true,
            0,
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

const MAX_CONDITION_OPS: usize = 64;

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
) -> Result<MediaCondition, ParseError> {
    let trimmed = trim_ws(tokens);
    let mut pos = 0;
    let mut items = Vec::new();
    let mut combinator: Option<BoolCombinator> = None;
    let mut ops = 0usize;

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
            ops += 1;
            if ops > MAX_CONDITION_OPS {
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
            items.push(parse_media_paren_depth(inner, profile, features, depth)?);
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
            let inner_cond = parse_media_paren_depth(sub, profile, out, depth + 1)?;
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
        return parse_media_condition_chain(trimmed, profile, out, true, depth + 1);
    }

    // 传统 `feature: value` 语法
    if let Some(colon_idx) = trimmed
        .iter()
        .position(|t| matches!(t.token, CssToken::Colon))
    {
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
    trimmed: &[SpannedToken],
    pos: &mut usize,
    profile: SelectorProfile,
    features: &mut Vec<ContainerFeature>,
    depth: usize,
) -> Result<ContainerCondition, ParseError> {
    if matches!(trimmed[*pos].token, CssToken::LeftParen) {
        let open = trimmed[*pos].span.offset;
        *pos += 1;
        let inner = take_paren(trimmed, pos, open)?;
        parse_container_paren_depth(inner, profile, features, depth)
    } else if let CssToken::Function(fn_name) = &trimmed[*pos].token {
        let open = trimmed[*pos].span.offset;
        let fn_name = fn_name.clone();
        *pos += 1;
        let _inner = take_paren(trimmed, pos, open)?;
        if profile == SelectorProfile::Restricted {
            return Err(ParseError::new(
                format!("unsupported `@container` function `{fn_name}(…)`"),
                open,
            )
            .with_suggestion("use inline-size range conditions such as `(width >= 30rem)`"));
        }
        let feat = ContainerFeature::Other(fn_name);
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
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    features: &mut Vec<ContainerFeature>,
    depth: usize,
) -> Result<ContainerCondition, ParseError> {
    let trimmed = trim_ws(tokens);
    let mut pos = 0;
    let mut items = Vec::new();
    let mut combinator: Option<BoolCombinator> = None;
    let mut ops = 0usize;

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
            ops += 1;
            if ops > MAX_CONDITION_OPS {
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
            trimmed, &mut pos, profile, features, depth,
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
    inner: &[SpannedToken],
    profile: SelectorProfile,
    out: &mut Vec<ContainerFeature>,
    depth: usize,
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
            let inner_cond = parse_container_in_parens(trimmed, &mut pos, profile, out, depth + 1)?;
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
    if matches!(
        trimmed[0].token,
        CssToken::LeftParen | CssToken::Function(_)
    ) {
        return parse_container_condition_chain(trimmed, profile, out, depth + 1);
    }
    if let Some(colon_idx) = trimmed
        .iter()
        .position(|t| matches!(t.token, CssToken::Colon))
    {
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
    let mut range_conds = Vec::new();
    parse_range_feature(trimmed, |axis, op, value, offset| {
        let feat = match axis {
            "width" | "inline-size" => ContainerFeature::InlineSize { op, value },
            "height" | "block-size" => ContainerFeature::BlockSize { op, value },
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

fn parse_range_feature(
    tokens: &[SpannedToken],
    mut emit: impl FnMut(&str, RangeOp, CssValue, usize) -> Result<(), ParseError>,
) -> Result<(), ParseError> {
    // 把区间按比较符切片，支持 `width >= 48rem`、`48rem <= width` 与 `40rem <= width < 64rem`。
    let mut ops: Vec<(usize, usize, RangeOp)> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].token {
            CssToken::Delim('<') => {
                if matches!(
                    tokens.get(i + 1).map(|t| &t.token),
                    Some(CssToken::Delim('='))
                ) {
                    ops.push((i, i + 2, RangeOp::Le));
                    i += 2;
                } else {
                    ops.push((i, i + 1, RangeOp::Lt));
                    i += 1;
                }
            }
            CssToken::Delim('>') => {
                if matches!(
                    tokens.get(i + 1).map(|t| &t.token),
                    Some(CssToken::Delim('='))
                ) {
                    ops.push((i, i + 2, RangeOp::Ge));
                    i += 2;
                } else {
                    ops.push((i, i + 1, RangeOp::Gt));
                    i += 1;
                }
            }
            CssToken::Delim('=') => {
                ops.push((i, i + 1, RangeOp::Eq));
                i += 1;
            }
            _ => i += 1,
        }
    }
    let flip = |op: RangeOp| match op {
        RangeOp::Lt => RangeOp::Gt,
        RangeOp::Le => RangeOp::Ge,
        RangeOp::Gt => RangeOp::Lt,
        RangeOp::Ge => RangeOp::Le,
        RangeOp::Eq => RangeOp::Eq,
    };
    match ops.as_slice() {
        [(s, e, op)] => {
            let lhs = trim_ws(&tokens[..*s]);
            let rhs = trim_ws(&tokens[*e..]);
            if let [
                SpannedToken {
                    token: CssToken::Ident(axis),
                    span,
                },
            ] = lhs
            {
                if rhs.is_empty() {
                    return Err(ParseError::new(
                        format!("missing comparison value for `{axis}`"),
                        span.offset,
                    ));
                }
                let val = parse_value_tokens(rhs)?;
                emit(&axis.to_ascii_lowercase(), *op, val, span.offset)
            } else if let [
                SpannedToken {
                    token: CssToken::Ident(axis),
                    span,
                },
            ] = rhs
            {
                if lhs.is_empty() {
                    return Err(ParseError::new(
                        format!("missing comparison value for `{axis}`"),
                        span.offset,
                    ));
                }
                let val = parse_value_tokens(lhs)?;
                emit(&axis.to_ascii_lowercase(), flip(*op), val, span.offset)
            } else {
                Err(ParseError::new(
                    "invalid range query: expected feature name on one side of comparison",
                    tokens.first().map_or(0, |t| t.span.offset),
                ))
            }
        }
        [(s1, e1, op1), (s2, e2, op2)] => {
            let compatible = matches!(
                (op1, op2),
                (RangeOp::Lt | RangeOp::Le, RangeOp::Lt | RangeOp::Le)
                    | (RangeOp::Gt | RangeOp::Ge, RangeOp::Gt | RangeOp::Ge)
            );
            if !compatible {
                return Err(ParseError::new(
                    "contradictory comparison operators in double-ended range query",
                    tokens.first().map_or(0, |t| t.span.offset),
                ));
            }
            let left = trim_ws(&tokens[..*s1]);
            let mid = trim_ws(&tokens[*e1..*s2]);
            let right = trim_ws(&tokens[*e2..]);
            let [
                SpannedToken {
                    token: CssToken::Ident(axis),
                    span,
                },
            ] = mid
            else {
                return Err(ParseError::new(
                    "invalid double-ended range query: feature name must be in the middle",
                    tokens.first().map_or(0, |t| t.span.offset),
                ));
            };
            if left.is_empty() || right.is_empty() {
                return Err(ParseError::new(
                    format!("missing bound in double-ended range query for `{axis}`"),
                    span.offset,
                ));
            }
            let lower_axis = axis.to_ascii_lowercase();
            let v1 = parse_value_tokens(left)?;
            let v2 = parse_value_tokens(right)?;
            emit(&lower_axis, flip(*op1), v1, span.offset)?;
            emit(&lower_axis, *op2, v2, span.offset)
        }
        _ => Err(ParseError::new(
            "expected `feature: value` or range comparison in query",
            tokens.first().map_or(0, |t| t.span.offset),
        )),
    }
}

const MAX_SUPPORTS_OPS: usize = 64;

fn parse_supports_root(
    tokens: &[SpannedToken],
    pos: &mut usize,
) -> Result<SupportsCondition, ParseError> {
    let mut ops = 0usize;
    parse_supports_condition_depth(tokens, pos, 0, &mut ops)
}

/// 按 CSS Conditional Rules Level 3 解析 `<supports-condition>`：
/// 要么是单个 `not <supports-in-parens>`，要么是同质 `and` 链或同质 `or` 链；
/// 混用 `and`/`or` 或在 `and`/`or` 后直接写未加括号的 `not` 必须显式加括号。
fn parse_supports_condition_depth(
    tokens: &[SpannedToken],
    pos: &mut usize,
    depth: usize,
    ops: &mut usize,
) -> Result<SupportsCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@supports` condition nesting exceeds maximum depth",
            tokens.get(*pos).map_or(0, |t| t.span.offset),
        ));
    }
    skip_ws(tokens, pos);
    let Some(tok) = tokens.get(*pos) else {
        return Err(ParseError::new("expected `@supports` condition", 0));
    };
    if let CssToken::Ident(kw) = &tok.token
        && kw.eq_ignore_ascii_case("not")
    {
        *ops += 1;
        if *ops > MAX_SUPPORTS_OPS {
            return Err(ParseError::new(
                "`@supports` condition exceeds maximum operator count",
                tok.span.offset,
            ));
        }
        *pos += 1;
        let inner = parse_supports_in_parens_depth(tokens, pos, depth + 1, ops)?;
        return Ok(SupportsCondition::Not(Box::new(inner)));
    }
    let mut lhs = parse_supports_in_parens_depth(tokens, pos, depth, ops)?;
    let mut chain_is_and: Option<bool> = None;
    loop {
        skip_ws(tokens, pos);
        let Some(SpannedToken {
            token: CssToken::Ident(kw),
            span,
        }) = tokens.get(*pos)
        else {
            break;
        };
        let is_and = if kw.eq_ignore_ascii_case("and") {
            true
        } else if kw.eq_ignore_ascii_case("or") {
            false
        } else {
            break;
        };
        if let Some(prev_is_and) = chain_is_and
            && prev_is_and != is_and
        {
            return Err(ParseError::new(
                "mixed `and`/`or` in `@supports` requires parentheses",
                span.offset,
            ));
        }
        chain_is_and = Some(is_and);
        *ops += 1;
        if *ops > MAX_SUPPORTS_OPS {
            return Err(ParseError::new(
                "`@supports` condition exceeds maximum operator count",
                span.offset,
            ));
        }
        *pos += 1;
        let rhs = parse_supports_in_parens_depth(tokens, pos, depth, ops)?;
        lhs = if is_and {
            SupportsCondition::And(Box::new(lhs), Box::new(rhs))
        } else {
            SupportsCondition::Or(Box::new(lhs), Box::new(rhs))
        };
    }
    Ok(lhs)
}

fn parse_supports_in_parens_depth(
    tokens: &[SpannedToken],
    pos: &mut usize,
    depth: usize,
    ops: &mut usize,
) -> Result<SupportsCondition, ParseError> {
    if depth > MAX_QUERY_DEPTH {
        return Err(ParseError::new(
            "`@supports` condition nesting exceeds maximum depth",
            tokens.get(*pos).map_or(0, |t| t.span.offset),
        ));
    }
    skip_ws(tokens, pos);
    let Some(tok) = tokens.get(*pos) else {
        return Err(ParseError::new("expected `@supports` condition", 0));
    };
    let offset = tok.span.offset;
    match &tok.token {
        CssToken::Function(name) if name.eq_ignore_ascii_case("selector") => {
            *pos += 1;
            let inner = take_paren(tokens, pos, offset)?;
            let text = render_tokens(inner);
            // 按 CSS Conditional Rules Level 4，未知选择器在 `selector(...)` 内不报错，
            // 仅在静态求值阶段返回 false。
            Ok(SupportsCondition::Selector(text))
        }
        CssToken::LeftParen => {
            *pos += 1;
            let inner = take_paren(tokens, pos, offset)?;
            let trimmed = trim_ws(inner);
            // 区分嵌套条件 `(not (...))` / `((...) and (...))` 与声明 `(prop: val)`；
            // `(not: value)` 中 `not` 后紧跟冒号，按声明查询解析。
            let second_non_ws = trimmed
                .iter()
                .skip(1)
                .find(|t| !matches!(t.token, CssToken::Whitespace))
                .map(|t| &t.token);
            let is_nested_cond =
                matches!(trimmed.first().map(|t| &t.token), Some(CssToken::LeftParen))
                    || (matches!(
                        trimmed.first().map(|t| &t.token),
                        Some(CssToken::Ident(kw)) if kw.eq_ignore_ascii_case("not")
                    ) && !matches!(second_non_ws, Some(CssToken::Colon)))
                    || matches!(
                        trimmed.first().map(|t| &t.token),
                        Some(CssToken::Function(f)) if f.eq_ignore_ascii_case("selector")
                    );
            if is_nested_cond {
                let mut sub_pos = 0;
                let cond = parse_supports_condition_depth(trimmed, &mut sub_pos, depth + 1, ops)?;
                skip_ws(trimmed, &mut sub_pos);
                if let Some(extra) = trimmed.get(sub_pos) {
                    return Err(ParseError::new(
                        format!(
                            "unexpected trailing token `{:?}` in `@supports` group",
                            extra.token
                        ),
                        extra.span.offset,
                    ));
                }
                return Ok(cond);
            }
            if let Some(colon) = inner
                .iter()
                .position(|t| matches!(t.token, CssToken::Colon))
            {
                let left = trim_ws(&inner[..colon]);
                let raw_right = &inner[colon + 1..];
                let right = trim_ws(raw_right);
                let [
                    SpannedToken {
                        token: CssToken::Ident(prop),
                        ..
                    },
                ] = left
                else {
                    return Err(ParseError::new(
                        "expected single property name in `@supports (prop: val)`",
                        offset,
                    ));
                };
                if right.is_empty() && !prop.starts_with("--") {
                    return Err(ParseError::new(
                        format!("missing value for `{prop}` in `@supports`"),
                        offset,
                    ));
                }
                // `@supports (prop: val)` 只包含单条声明，不允许顶层分号（如 `(display: flex;)`）或错配分组。
                let mut stack = Vec::new();
                for tok in right {
                    if matches!(tok.token, CssToken::Semicolon) && stack.is_empty() {
                        return Err(ParseError::new(
                            "unexpected `;` inside `@supports (prop: val)`",
                            tok.span.offset,
                        ));
                    }
                    step_delim(&mut stack, &tok.token)
                        .map_err(|msg| ParseError::new(msg, tok.span.offset))?;
                }
                if !stack.is_empty() {
                    return Err(ParseError::new(
                        "unterminated delimiter inside `@supports (prop: val)`",
                        offset,
                    ));
                }
                let value = if prop.starts_with("--") {
                    render_tokens_raw(raw_right)
                } else {
                    render_tokens(right)
                };
                return Ok(SupportsCondition::Declaration {
                    property: prop.clone(),
                    value,
                });
            }
            Err(ParseError::new(
                "invalid `@supports` parenthesized condition",
                offset,
            ))
        }
        _ => Err(ParseError::new(
            "expected `(...)`, `not (...)`, or `selector(...)` in `@supports`",
            offset,
        )),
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

fn skip_ws(tokens: &[SpannedToken], pos: &mut usize) {
    while matches!(
        tokens.get(*pos),
        Some(SpannedToken {
            token: CssToken::Whitespace,
            ..
        })
    ) {
        *pos += 1;
    }
}

fn take_paren<'a>(
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    open_offset: usize,
) -> Result<&'a [SpannedToken], ParseError> {
    let start = *pos;
    let mut stack = vec![DelimKind::Paren];
    while *pos < tokens.len() {
        step_delim(&mut stack, &tokens[*pos].token)
            .map_err(|msg| ParseError::new(msg, tokens[*pos].span.offset))?;
        if stack.is_empty() {
            let slice = &tokens[start..*pos];
            *pos += 1;
            return Ok(slice);
        }
        *pos += 1;
    }
    Err(ParseError::new(
        "unterminated `(` in at-rule prelude",
        open_offset,
    ))
}

fn split_commas(tokens: &[SpannedToken]) -> Result<Vec<&[SpannedToken]>, ParseError> {
    let mut parts = Vec::new();
    let mut stack = Vec::new();
    let mut start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if matches!(tok.token, CssToken::Comma) && stack.is_empty() {
            parts.push(&tokens[start..idx]);
            start = idx + 1;
            continue;
        }
        step_delim(&mut stack, &tok.token).map_err(|msg| ParseError::new(msg, tok.span.offset))?;
    }
    if !stack.is_empty() {
        return Err(ParseError::new("unterminated delimiter in at-rule", 0));
    }
    parts.push(&tokens[start..]);
    Ok(parts)
}
