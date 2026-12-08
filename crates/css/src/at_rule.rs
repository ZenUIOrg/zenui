//! 六种受支持 at-rule 的结构化 AST 与解析器。
//!
//! ZenUI 接受的 at-rule 封闭为六个：`@media`、`@container`、`@supports`、
//! `@starting-style`、`@keyframes`、`@property`（ADR-0073 / ADR-0076）。
//! `@media` 与 `@container` 的查询条件保持符号值（含 `rem` 与单位），不读取主题
//! 或环境；`@supports` 提供展开期静态求值入口。

use crate::lexer::{CssToken, ParseError, SpannedToken, tokenize};
use crate::selector::SelectorProfile;
use crate::value::{CssValue, parse_value_tokens};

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

/// 单条 `@media` 查询（可带 `not`、媒体类型与由 `and` 连接的特征条件）。
#[derive(Clone, Debug, PartialEq)]
pub struct MediaQuery {
    /// 是否以 `not` 取反整条查询。
    pub negated: bool,
    /// 可选媒体类型。
    pub media_type: Option<MediaType>,
    /// 须同时满足的特征列表。
    pub features: Vec<MediaFeature>,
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

/// `@container` 查询。
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerQuery {
    /// 可选具名容器名。
    pub name: Option<String>,
    /// 是否整体取反（`not (...)`）。
    pub negated: bool,
    /// 须同时满足的尺寸特征。
    pub features: Vec<ContainerFeature>,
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
    let mut expect_and = false;
    while pos < trimmed.len() {
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            break;
        }
        if expect_and {
            if negated {
                return Err(ParseError::new(
                    "`not (...)` in `@container` cannot be followed by `and` without outer parentheses",
                    trimmed[pos].span.offset,
                ));
            }
            if let Some(SpannedToken {
                token: CssToken::Ident(kw),
                ..
            }) = trimmed.get(pos)
                && kw.eq_ignore_ascii_case("and")
            {
                pos += 1;
                expect_and = false;
                continue;
            }
            return Err(ParseError::new(
                "expected `and` between `@container` conditions",
                trimmed[pos].span.offset,
            ));
        }
        if matches!(trimmed[pos].token, CssToken::LeftParen) {
            let open = trimmed[pos].span.offset;
            pos += 1;
            let inner = take_paren(trimmed, &mut pos, open)?;
            parse_container_paren(inner, &mut features)?;
            expect_and = true;
        } else if let CssToken::Function(fn_name) = &trimmed[pos].token {
            let open = trimmed[pos].span.offset;
            let fn_name = fn_name.clone();
            pos += 1;
            let _inner = take_paren(trimmed, &mut pos, open)?;
            if profile == SelectorProfile::Restricted {
                return Err(ParseError::new(
                    format!("unsupported `@container` function `{fn_name}(…)`"),
                    open,
                )
                .with_suggestion("use inline-size range conditions such as `(width >= 30rem)`"));
            }
            features.push(ContainerFeature::Other(fn_name));
            expect_and = true;
        } else {
            return Err(ParseError::new(
                "expected `(...)` condition in `@container`",
                trimmed[pos].span.offset,
            ));
        }
    }
    if !expect_and && !features.is_empty() {
        return Err(ParseError::new(
            "trailing `and` without condition in `@container`",
            trimmed.last().map_or(0, |t| t.span.offset),
        ));
    }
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

    let mut expect_and = media_type.is_some();
    let mut saw_trailing_and = false;
    while pos < trimmed.len() {
        skip_ws(trimmed, &mut pos);
        if pos >= trimmed.len() {
            break;
        }
        if expect_and {
            if negated && media_type.is_none() {
                return Err(ParseError::new(
                    "`not (...)` in `@media` cannot be followed by `and` without outer parentheses",
                    trimmed[pos].span.offset,
                ));
            }
            if let Some(SpannedToken {
                token: CssToken::Ident(kw),
                ..
            }) = trimmed.get(pos)
                && kw.eq_ignore_ascii_case("and")
            {
                pos += 1;
                expect_and = false;
                saw_trailing_and = true;
                continue;
            }
            return Err(ParseError::new(
                "expected `and` before next `@media` feature",
                trimmed[pos].span.offset,
            ));
        }
        if matches!(trimmed[pos].token, CssToken::LeftParen) {
            let open = trimmed[pos].span.offset;
            pos += 1;
            let inner = take_paren(trimmed, &mut pos, open)?;
            parse_media_paren(inner, profile, &mut features)?;
            expect_and = true;
            saw_trailing_and = false;
        } else {
            return Err(ParseError::new(
                "expected `(...)` feature in `@media`",
                trimmed[pos].span.offset,
            ));
        }
    }

    if saw_trailing_and {
        return Err(ParseError::new(
            "trailing `and` without feature in `@media`",
            trimmed.last().map_or(0, |t| t.span.offset),
        ));
    }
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
    })
}

/// 条件查询（`@media`/`@container`/`@supports`）允许的最大递归嵌套深度。
pub const MAX_QUERY_DEPTH: usize = 32;

fn parse_media_paren(
    inner: &[SpannedToken],
    profile: SelectorProfile,
    out: &mut Vec<MediaFeature>,
) -> Result<(), ParseError> {
    parse_media_paren_depth(inner, profile, out, 0)
}

fn parse_media_paren_depth(
    inner: &[SpannedToken],
    profile: SelectorProfile,
    out: &mut Vec<MediaFeature>,
    depth: usize,
) -> Result<(), ParseError> {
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
    // 支持嵌套 `((width >= 40rem) and (width < 64rem))`
    if matches!(trimmed[0].token, CssToken::LeftParen) {
        let mut pos = 0;
        let mut expect_and = false;
        let mut trailing_and = false;
        while pos < trimmed.len() {
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                break;
            }
            if expect_and {
                if let Some(SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                }) = trimmed.get(pos)
                    && kw.eq_ignore_ascii_case("and")
                {
                    pos += 1;
                    expect_and = false;
                    trailing_and = true;
                    continue;
                }
                return Err(ParseError::new(
                    "expected `and` inside nested `@media` group",
                    trimmed[pos].span.offset,
                ));
            }
            if matches!(trimmed[pos].token, CssToken::LeftParen) {
                let open = trimmed[pos].span.offset;
                pos += 1;
                let sub = take_paren(trimmed, &mut pos, open)?;
                parse_media_paren_depth(sub, profile, out, depth + 1)?;
                expect_and = true;
                trailing_and = false;
            } else {
                return Err(ParseError::new(
                    "unexpected token inside nested `@media` group",
                    trimmed[pos].span.offset,
                ));
            }
        }
        if trailing_and {
            return Err(ParseError::new(
                "trailing `and` inside nested `@media` group",
                trimmed.last().map_or(0, |t| t.span.offset),
            ));
        }
        return Ok(());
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
        out.push(feat);
        return Ok(());
    }

    // CSS Media Queries Level 4 范围语法：`width >= 48rem` 或 `40rem <= width < 64rem`
    parse_range_feature(trimmed, |axis, op, value, offset| match axis {
        "width" => {
            out.push(MediaFeature::Width { op, value });
            Ok(())
        }
        "height" => {
            out.push(MediaFeature::Height { op, value });
            Ok(())
        }
        other => Err(ParseError::new(
            format!("unsupported `@media` range feature `{other}`"),
            offset,
        )),
    })
}

fn parse_container_paren(
    inner: &[SpannedToken],
    out: &mut Vec<ContainerFeature>,
) -> Result<(), ParseError> {
    parse_container_paren_depth(inner, out, 0)
}

fn parse_container_paren_depth(
    inner: &[SpannedToken],
    out: &mut Vec<ContainerFeature>,
    depth: usize,
) -> Result<(), ParseError> {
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
    if matches!(trimmed[0].token, CssToken::LeftParen) {
        let mut pos = 0;
        let mut expect_and = false;
        let mut trailing_and = false;
        while pos < trimmed.len() {
            skip_ws(trimmed, &mut pos);
            if pos >= trimmed.len() {
                break;
            }
            if expect_and {
                if let Some(SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                }) = trimmed.get(pos)
                    && kw.eq_ignore_ascii_case("and")
                {
                    pos += 1;
                    expect_and = false;
                    trailing_and = true;
                    continue;
                }
                return Err(ParseError::new(
                    "expected `and` inside nested `@container` group",
                    trimmed[pos].span.offset,
                ));
            }
            if matches!(trimmed[pos].token, CssToken::LeftParen) {
                let open = trimmed[pos].span.offset;
                pos += 1;
                let sub = take_paren(trimmed, &mut pos, open)?;
                parse_container_paren_depth(sub, out, depth + 1)?;
                expect_and = true;
                trailing_and = false;
            } else {
                return Err(ParseError::new(
                    "unexpected token inside nested `@container` group",
                    trimmed[pos].span.offset,
                ));
            }
        }
        if trailing_and {
            return Err(ParseError::new(
                "trailing `and` inside nested `@container` group",
                trimmed.last().map_or(0, |t| t.span.offset),
            ));
        }
        return Ok(());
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
        out.push(feat);
        return Ok(());
    }
    parse_range_feature(trimmed, |axis, op, value, offset| match axis {
        "width" | "inline-size" => {
            out.push(ContainerFeature::InlineSize { op, value });
            Ok(())
        }
        "height" | "block-size" => {
            out.push(ContainerFeature::BlockSize { op, value });
            Ok(())
        }
        other => Err(ParseError::new(
            format!("unsupported `@container` range feature `{other}`"),
            offset,
        )),
    })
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
            // 区分嵌套条件 `(not (...))` / `((...) and (...))` 与声明 `(prop: val)`。
            let is_nested_cond =
                matches!(trimmed.first().map(|t| &t.token), Some(CssToken::LeftParen))
                    || matches!(
                        trimmed.first().map(|t| &t.token),
                        Some(CssToken::Ident(kw)) if kw.eq_ignore_ascii_case("not")
                    )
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
            if let Some(colon) = trimmed
                .iter()
                .position(|t| matches!(t.token, CssToken::Colon))
            {
                let left = trim_ws(&trimmed[..colon]);
                let right = trim_ws(&trimmed[colon + 1..]);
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
                // `@supports (prop: val)` 只包含单条声明，不允许顶层分号（如 `(display: flex;)`）。
                let mut depth_brace = 0usize;
                for tok in right {
                    match tok.token {
                        CssToken::LeftParen
                        | CssToken::Function(_)
                        | CssToken::LeftBracket
                        | CssToken::LeftBrace => depth_brace += 1,
                        CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                            depth_brace = depth_brace.saturating_sub(1);
                        }
                        CssToken::Semicolon if depth_brace == 0 => {
                            return Err(ParseError::new(
                                "unexpected `;` inside `@supports (prop: val)`",
                                tok.span.offset,
                            ));
                        }
                        _ => {}
                    }
                }
                return Ok(SupportsCondition::Declaration {
                    property: prop.clone(),
                    value: render_tokens(right),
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
    let mut depth = 1usize;
    while *pos < tokens.len() {
        match tokens[*pos].token {
            CssToken::LeftParen | CssToken::Function(_) => depth += 1,
            CssToken::RightParen => {
                depth -= 1;
                if depth == 0 {
                    let slice = &tokens[start..*pos];
                    *pos += 1;
                    return Ok(slice);
                }
            }
            _ => {}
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
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => depth += 1,
            CssToken::RightParen => {
                if depth == 0 {
                    return Err(ParseError::new(
                        "unexpected `)` in at-rule",
                        tok.span.offset,
                    ));
                }
                depth -= 1;
            }
            CssToken::Comma if depth == 0 => {
                parts.push(&tokens[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err(ParseError::new("unterminated `(` in at-rule", 0));
    }
    parts.push(&tokens[start..]);
    Ok(parts)
}

/// 按 CSSOM 规则转义单个 CSS 标识符，供序列化与 `@supports` 复解析安全往返。
pub fn escape_css_ident(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len());
    write_css_ident(&mut out, ident, true);
    out
}

fn write_css_ident(out: &mut String, ident: &str, escape_leading_digit: bool) {
    use std::fmt::Write as _;
    let first_is_dash = ident.starts_with('-');
    if escape_leading_digit && ident == "-" {
        out.push_str("\\-");
        return;
    }
    for (idx, ch) in ident.chars().enumerate() {
        if ch == '\0' {
            out.push('\u{FFFD}');
            continue;
        }
        if matches!(ch, '\x01'..='\x1F' | '\x7F')
            || (escape_leading_digit
                && ch.is_ascii_digit()
                && (idx == 0 || (idx == 1 && first_is_dash)))
        {
            let _ = write!(out, "\\{:x} ", ch as u32);
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || !ch.is_ascii() {
            out.push(ch);
        } else {
            out.push('\\');
            out.push(ch);
        }
    }
}

fn render_tokens(tokens: &[SpannedToken]) -> String {
    let tokens = trim_ws(tokens);
    let mut out = String::new();
    for tok in tokens {
        match &tok.token {
            CssToken::Ident(s) => write_css_ident(&mut out, s, true),
            CssToken::Function(s) => {
                write_css_ident(&mut out, s, true);
                out.push('(');
            }
            CssToken::AtKeyword(s) => {
                out.push('@');
                write_css_ident(&mut out, s, true);
            }
            CssToken::Hash { value, is_id } => {
                out.push('#');
                write_css_ident(&mut out, value, *is_id);
            }
            CssToken::String(s) => {
                out.push('"');
                for ch in s.chars() {
                    match ch {
                        '\\' => out.push_str("\\\\"),
                        '"' => out.push_str("\\\""),
                        '\n' => out.push_str("\\A "),
                        '\r' => out.push_str("\\D "),
                        '\x0C' => out.push_str("\\C "),
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            CssToken::Number { raw, .. } => out.push_str(raw),
            CssToken::Percentage { raw, .. } => {
                out.push_str(raw);
                out.push('%');
            }
            CssToken::Dimension { raw, unit, .. } => {
                out.push_str(raw);
                write_css_ident(&mut out, unit, true);
            }
            CssToken::Delim(c) => out.push(*c),
            CssToken::Colon => out.push(':'),
            CssToken::Semicolon => out.push(';'),
            CssToken::Comma => out.push(','),
            CssToken::Whitespace => out.push(' '),
            CssToken::LeftParen => out.push('('),
            CssToken::RightParen => out.push(')'),
            CssToken::LeftBracket => out.push('['),
            CssToken::RightBracket => out.push(']'),
            CssToken::LeftBrace => out.push('{'),
            CssToken::RightBrace => out.push('}'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_media_range_and_features() {
        let mq = parse_media_query_list(
            "screen and (width >= 48rem) and (prefers-color-scheme: dark)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert_eq!(mq.queries.len(), 1);
        assert_eq!(mq.queries[0].media_type, Some(MediaType::Screen));
        assert_eq!(mq.queries[0].features.len(), 2);

        let double =
            parse_media_query_list("(40rem <= width < 64rem)", SelectorProfile::Restricted)
                .unwrap();
        assert_eq!(double.queries[0].features.len(), 2);
    }

    #[test]
    fn parses_named_container_and_supports_evaluation() {
        let cq =
            parse_container_query("sidebar (width >= 30rem)", SelectorProfile::Restricted).unwrap();
        assert_eq!(cq.name.as_deref(), Some("sidebar"));
        assert_eq!(cq.features.len(), 1);

        let sup = parse_supports_condition(
            "(display: flex) and (not (backdrop-filter: blur(4px)))",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert!(sup.evaluate(&|p, _| p == "display", &|_| false));
        assert!(!sup.evaluate(&|_, _| true, &|_| false));

        // `@supports` 中包含转义引号的字符串在序列化后仍可安全复解析。
        let quoted =
            parse_supports_condition(r#"(content: "a\"b\\c")"#, SelectorProfile::Restricted)
                .unwrap();
        assert_eq!(
            quoted,
            SupportsCondition::Declaration {
                property: "content".to_owned(),
                value: r#""a\"b\\c""#.to_owned(),
            }
        );

        // 超长 `and` 链在操作符上限处被拒绝，防止左深递归栈溢出。
        let long_chain = std::iter::repeat_n("(display: flex)", 80)
            .collect::<Vec<_>>()
            .join(" and ");
        assert!(parse_supports_condition(&long_chain, SelectorProfile::Restricted).is_err());
    }

    #[test]
    fn supports_selector_preserves_css_escapes_on_round_trip() {
        for raw in [
            r"selector(.sm\:flex)",
            r"selector(.a\ b)",
            r"selector(.a\ )",
            r#"selector(.a\"b)"#,
            r"selector(.a\\b)",
            r"selector(.\31 x)",
        ] {
            let cond = parse_supports_condition(raw, SelectorProfile::Restricted).unwrap();
            let SupportsCondition::Selector(rendered) = cond else {
                panic!("expected selector condition for `{raw}`");
            };
            let reparsed =
                crate::selector::parse_selector_list(&rendered, SelectorProfile::Restricted)
                    .unwrap_or_else(|e| panic!("failed to reparse `{rendered}` from `{raw}`: {e}"));
            assert_eq!(reparsed.selectors.len(), 1);
        }

        // `@supports` 声明查询拒绝顶层分号注入，并禁止无括号混用 `and`/`or`/`not`。
        assert!(parse_supports_condition("(display: flex;)", SelectorProfile::Restricted).is_err());
        assert!(
            parse_supports_condition("(display: flex; color: red)", SelectorProfile::Restricted)
                .is_err()
        );
        assert!(
            parse_supports_condition(
                "(display: flex) and (color: red) or (display: grid)",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_supports_condition(
                "not (display: flex) and (color: red)",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_supports_condition(
                "(display: flex) and not (color: red)",
                SelectorProfile::Restricted
            )
            .is_err()
        );
        assert!(
            parse_supports_condition(
                "((display: flex) and (color: red)) or (display: grid)",
                SelectorProfile::Restricted
            )
            .is_ok()
        );

        // `@container` 拒绝 CSS 条件关键字与全局关键字作为容器名。
        for reserved in [
            "none", "and", "or", "default", "initial", "inherit", "unset",
        ] {
            assert!(
                parse_container_query(
                    &format!("{reserved} (width >= 10px)"),
                    SelectorProfile::Restricted
                )
                .is_err(),
                "`{reserved}` must be rejected as @container name"
            );
        }
    }
}
