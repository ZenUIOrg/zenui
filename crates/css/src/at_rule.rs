//! 本模块解析的六种受支持 at-rule 的结构化 AST 与解析器。
//!
//! 本模块覆盖作者面与 S01 接受的六种 at-rule：`@media`、`@container`、`@supports`、
//! `@starting-style`、`@keyframes`、`@property`（ADR-0073 / ADR-0076）；`FullCascade`
//! 参考档下的 `@layer` 声明与块由 `parser` 模块解析。
//! `@media` 与 `@container` 的查询条件保持符号值（含 `rem` 与单位），不读取主题
//! 或环境；`@supports` 提供展开期静态求值入口。

pub use crate::at_rule_container_style::{StyleCondition, StyleFeature};
use crate::at_rule_container_style::{StyleParseErr, parse_style_query_condition};
pub use crate::at_rule_media::{parse_media_query_list, parse_media_query_list_full_cascade};
use crate::at_rule_supports::parse_supports_root;
use crate::lexer::{CssToken, ParseError, SpannedToken, tokenize};
use crate::parser_decls::is_hard_budget_error;
use crate::selector::SelectorProfile;
use crate::value::{CssValue, ListSeparator, Unit, parse_value_tokens};

pub use crate::at_rule_tokens::{escape_css_ident, render_tokens_raw};
pub(crate) use crate::at_rule_tokens::{
    find_top_level_colon, has_top_level_range_op, parse_range_feature, skip_ws, split_commas,
    take_paren, trim_ws, validate_general_enclosed_tokens,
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
    /// `resolution` 比较（`min-resolution` / `max-resolution` / `resolution >= 1dppx`，仅 `FullCascade` 接受）。
    Resolution {
        /// 比较运算符。
        op: RangeOp,
        /// 分辨率值（`dppx`/`x`/`dpi`/`dpcm` 或 `calc(...)`）。
        value: CssValue,
    },
    /// `color` 比较（`min-color` / `max-color` / `color >= 8`，仅 `FullCascade` 接受）。
    Color {
        /// 比较运算符。
        op: RangeOp,
        /// 整数或 `calc(...)`。
        value: CssValue,
    },
    /// `monochrome` 比较（`min-monochrome` / `max-monochrome` / `monochrome >= 0`，仅 `FullCascade` 接受）。
    Monochrome {
        /// 比较运算符。
        op: RangeOp,
        /// 整数或 `calc(...)`。
        value: CssValue,
    },
    /// `color-index` 比较（`min-color-index` / `max-color-index` / `color-index >= 0`，仅 `FullCascade` 接受）。
    ColorIndex {
        /// 比较运算符。
        op: RangeOp,
        /// 整数或 `calc(...)`。
        value: CssValue,
    },
    /// `-webkit-device-pixel-ratio` 比较（含 `min`/`max` 与范围语法，仅 `FullCascade` 接受）。
    DevicePixelRatio {
        /// 比较运算符。
        op: RangeOp,
        /// 数值或 `calc(...)`。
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
    /// CSS Media Queries Level 4 `<general-enclosed>`（仅 `FullCascade` 产生，Kleene 三值逻辑求值为 `Unknown`）。
    GeneralEnclosed,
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
    /// `font-tech(<font-tech>)` 字体技术支持检查（仅 `FullCascade` 接受）。
    FontTech(String),
    /// `font-format(<font-format>)` 字体格式支持检查（仅 `FullCascade` 接受）。
    FontFormat(String),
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

/// 匿名 `@layer` 段在 [`MAX_LAYER_NAME_BYTES`] 预算中占用的固定规范权重（不随内部序号位数变化）。
pub const ANON_LAYER_BUDGET_BYTES: usize = "(anonymous)".len();

/// 计算限定 `@layer` 名称用于预算判定的规范字节长度：
/// 具名段按实际字节数计费，内部消歧生成的 `(anonymous#...)` 段统一按固定常量
/// [`ANON_LAYER_BUDGET_BYTES`] 计费，保证预算判定与前序匿名层数量及批次号无关。
#[must_use]
pub fn layer_name_budget_bytes(qualified: &str) -> usize {
    if !qualified.contains("(anonymous#") {
        return qualified.len();
    }
    let bytes = qualified.as_bytes();
    let mut total = 0usize;
    let mut seg_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                let ch_len = qualified[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            continue;
        }
        if bytes[i] == b'.' {
            let seg = &qualified[seg_start..i];
            let seg_len = if seg.starts_with("(anonymous#") && seg.ends_with(')') {
                ANON_LAYER_BUDGET_BYTES
            } else {
                seg.len()
            };
            total = total.saturating_add(seg_len).saturating_add(1);
            i += 1;
            seg_start = i;
            continue;
        }
        i += 1;
    }
    let tail = &qualified[seg_start..];
    let tail_len = if tail.starts_with("(anonymous#") && tail.ends_with(')') {
        ANON_LAYER_BUDGET_BYTES
    } else {
        tail.len()
    };
    total.saturating_add(tail_len)
}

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

/// 按 CSS Animations 1 校验并解析 `@keyframes` 前导令牌中的单一关键帧名称（支持普通标识符或引号字符串，拒绝保留未引号关键字）。
///
/// # Errors
///
/// 前导不是单个合法标识符/字符串，或未引号使用了 `none`/`initial`/`inherit`/`unset`/`revert`/`revert-layer`/`default` 时返回 [`ParseError`]。
pub fn parse_keyframe_name_tokens(
    tokens: &[SpannedToken],
    offset: usize,
) -> Result<String, ParseError> {
    match crate::parser::trim_ws(tokens) {
        [
            SpannedToken {
                token: CssToken::Ident(n),
                span,
            },
        ] if !n.is_empty() => {
            if matches!(
                n.to_ascii_lowercase().as_str(),
                "none" | "default" | "initial" | "inherit" | "unset" | "revert" | "revert-layer"
            ) {
                return Err(ParseError::new(
                    format!(
                        "reserved keyword `{n}` cannot be used as an unquoted `@keyframes` name"
                    ),
                    span.offset,
                ));
            }
            Ok(n.clone())
        }
        [
            SpannedToken {
                token: CssToken::String(n),
                ..
            },
        ] if !n.is_empty() => Ok(n.clone()),
        _ => Err(ParseError::new(
            "`@keyframes` requires a single identifier or string name",
            offset,
        )),
    }
}

/// 在独立词法边界内解析原始 `@keyframes` 名称字符串（防前端 AST 文本拼接逃逸）。
///
/// # Errors
///
/// 词法失败或名称不符合 CSS Animations 1 规则时返回 [`ParseError`]。
pub fn parse_keyframe_name(raw: &str) -> Result<String, ParseError> {
    let tokens = tokenize(raw)?;
    parse_keyframe_name_tokens(&tokens, 0)
}

/// 在独立词法边界内解析关键帧停点选择器（`from`/`to`/`0%..=100%` 逗号列表）为万分之一百分点偏移（`0..=1_000_000`）。
///
/// # Errors
///
/// 词法失败、停点越界或包含非停点令牌时返回 [`ParseError`]。
pub fn parse_keyframe_selector_offsets_bp(raw: &str) -> Result<Vec<u32>, ParseError> {
    let tokens = tokenize(raw)?;
    let offsets = parse_keyframe_offsets(&tokens, 0)?;
    Ok(offsets
        .into_iter()
        .map(|p| (p * 10_000.0).round().clamp(0.0, 1_000_000.0) as u32)
        .collect())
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

/// 单条 `@container` 规则允许的最大逗号查询分支数。
pub const MAX_CONTAINER_QUERIES_PER_LIST: usize = 64;

/// 逗号分隔的 `@container` 查询列表（任一分支命中即生效，对齐 CSS Conditional 5 `<container-query>#`）。
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerQueryList {
    /// 逗号分隔的容器查询分支列表（至少包含一条查询）。
    pub queries: Vec<ContainerQuery>,
}

/// 解析逗号分隔的 `@container` 查询列表（`FullCascade` 支持多分支 `<container-query>#`，
/// `Restricted` 仅接受单条查询）。
///
/// 按 CSS Conditional 5，容器查询列表是非容错文法：任一分支为空、含非法名称或非法顶层语法
/// 时整条 `@container` 规则均解析失败；单个合法分支内部可包含 `<general-enclosed>`（仅使该分支
/// 求值为不匹配而不破坏同行其余合法分支）。
///
/// # Errors
///
/// 查询列表为空、分支数超上限、语法非法或受限档位包含逗号列表时返回 [`ParseError`]。
pub fn parse_container_query_list(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<ContainerQueryList, ParseError> {
    let tokens = tokenize(prelude)?;
    let trimmed = trim_ws(&tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new(
            "`@container` requires a query condition",
            0,
        ));
    }
    let groups = split_commas(trimmed)?;
    if profile == SelectorProfile::Restricted && groups.len() > 1 {
        return Err(ParseError::new(
            "comma-separated `@container` query lists are not supported in restricted profile",
            trimmed[0].span.offset,
        ));
    }
    if groups.len() > MAX_CONTAINER_QUERIES_PER_LIST {
        return Err(ParseError::new(
            format!(
                "`@container` query list exceeds maximum item count ({MAX_CONTAINER_QUERIES_PER_LIST})"
            ),
            trimmed[0].span.offset,
        ));
    }
    let mut queries = Vec::with_capacity(groups.len());
    let mut ops = 0usize;
    for group in groups {
        queries.push(parse_single_container_query(
            prelude, group, profile, &mut ops,
        )?);
    }
    Ok(ContainerQueryList { queries })
}

/// 解析单条 `@container` 前奏（不允许顶层逗号分隔多分支）。
///
/// # Errors
///
/// 查询语法非法、包含多条逗号分支或缺少条件括号时返回 [`ParseError`]。
pub fn parse_container_query(
    prelude: &str,
    profile: SelectorProfile,
) -> Result<ContainerQuery, ParseError> {
    let mut list = parse_container_query_list(prelude, profile)?;
    if list.queries.len() != 1 {
        return Err(ParseError::new(
            "expected a single `@container` query without `,`",
            0,
        ));
    }
    Ok(list.queries.pop().expect("checked length 1"))
}

fn parse_single_container_query(
    prelude: &str,
    tokens: &[SpannedToken],
    profile: SelectorProfile,
    ops: &mut usize,
) -> Result<ContainerQuery, ParseError> {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Err(ParseError::new(
            "`@container` requires a query condition",
            tokens.first().map_or(0, |t| t.span.offset),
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
        let inner_cond =
            parse_container_in_parens(prelude, trimmed, &mut pos, profile, &mut features, 0, ops)?;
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
            ops,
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
    let cond = parse_supports_root(prelude, &tokens, &mut pos, profile)?;
    skip_ws(&tokens, &mut pos);
    if let Some(tok) = tokens.get(pos) {
        return Err(ParseError::new(
            format!("unexpected token `{:?}` in `@supports`", tok.token),
            tok.span.offset,
        ));
    }
    Ok(cond)
}

/// 条件查询（`@media`/`@container`/`@supports`）允许的最大递归嵌套深度。
pub const MAX_QUERY_DEPTH: usize = 32;

/// 条件查询（`@media`/`@container`/`@supports`）允许的最大布尔运算符计数。
pub const MAX_CONDITION_OPS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoolCombinator {
    And,
    Or,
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
        let feat_len = features.len();
        match parse_container_paren_depth(src, inner, profile, features, depth, ops) {
            Ok(cond) => Ok(cond),
            Err(err) if is_hard_budget_error(&err) => Err(err),
            Err(_) if profile == SelectorProfile::FullCascade => {
                if depth > MAX_QUERY_DEPTH {
                    return Err(ParseError::new(
                        "`@container` condition nesting exceeds maximum depth",
                        open,
                    ));
                }
                validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
                features.truncate(feat_len);
                let feat = ContainerFeature::Other("general-enclosed".to_owned());
                features.push(feat.clone());
                Ok(ContainerCondition::Feature(feat))
            }
            Err(err) => Err(err),
        }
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
        if depth > MAX_QUERY_DEPTH {
            return Err(ParseError::new(
                "`@container` condition nesting exceeds maximum depth",
                open,
            ));
        }
        let feat = if fn_name.eq_ignore_ascii_case("style") {
            match parse_style_query_condition(src, inner, depth + 1, ops) {
                Ok(sc) => ContainerFeature::Style(sc),
                Err(StyleParseErr::GeneralEnclosed(_)) => {
                    validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
                    ContainerFeature::Other("general-enclosed".to_owned())
                }
                Err(err @ (StyleParseErr::Hard(_) | StyleParseErr::TrailingTokens(_))) => {
                    return Err(err.into_parse_error());
                }
            }
        } else {
            validate_general_enclosed_tokens(inner, MAX_QUERY_DEPTH.saturating_sub(depth))?;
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
            "min-width" | "min-inline-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::InlineSize {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-width" | "max-inline-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::InlineSize {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "width" | "inline-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::InlineSize {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            "min-height" | "min-block-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::BlockSize {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-height" | "max-block-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::BlockSize {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "height" | "block-size" => {
                validate_container_length_value(&val, span.offset)?;
                ContainerFeature::BlockSize {
                    op: RangeOp::Eq,
                    value: val,
                }
            }
            "orientation" if profile == SelectorProfile::FullCascade => {
                let orient = expect_ident_value(&val, span.offset)?;
                if !matches!(orient.as_str(), "portrait" | "landscape") {
                    return Err(ParseError::new(
                        format!("invalid `@container` orientation `{orient}`"),
                        span.offset,
                    ));
                }
                ContainerFeature::Orientation(orient)
            }
            "min-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&val, span.offset)?;
                ContainerFeature::AspectRatio {
                    op: RangeOp::Ge,
                    value: val,
                }
            }
            "max-aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&val, span.offset)?;
                ContainerFeature::AspectRatio {
                    op: RangeOp::Le,
                    value: val,
                }
            }
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&val, span.offset)?;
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
        if matches!(
            lower.as_str(),
            "width" | "inline-size" | "height" | "block-size" | "aspect-ratio" | "orientation"
        ) {
            let feat = ContainerFeature::Boolean(lower);
            out.push(feat.clone());
            return Ok(ContainerCondition::Feature(feat));
        }
    }
    let mut range_conds = Vec::new();
    parse_range_feature(trimmed, |axis, op, value, _raw_tokens, offset| {
        let feat = match axis {
            "width" | "inline-size" => {
                validate_container_length_value(&value, offset)?;
                ContainerFeature::InlineSize { op, value }
            }
            "height" | "block-size" => {
                validate_container_length_value(&value, offset)?;
                ContainerFeature::BlockSize { op, value }
            }
            "aspect-ratio" if profile == SelectorProfile::FullCascade => {
                validate_container_ratio_value(&value, offset)?;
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

fn is_css_length_unit(unit: &Unit) -> bool {
    match unit {
        Unit::Px
        | Unit::Pt
        | Unit::Rem
        | Unit::Em
        | Unit::Vw
        | Unit::Vh
        | Unit::Dvw
        | Unit::Dvh
        | Unit::Svw
        | Unit::Svh
        | Unit::Lvw
        | Unit::Lvh
        | Unit::Ch
        | Unit::Ex
        | Unit::Cap
        | Unit::Ic
        | Unit::Lh
        | Unit::Rlh
        | Unit::Cqw
        | Unit::Cqh
        | Unit::Cqi
        | Unit::Cqb
        | Unit::Cqmin
        | Unit::Cqmax => true,
        Unit::Other(s) => matches!(
            s.as_str(),
            "cm" | "mm"
                | "q"
                | "in"
                | "pc"
                | "rex"
                | "rch"
                | "rcap"
                | "ric"
                | "vi"
                | "vb"
                | "vmin"
                | "vmax"
                | "svi"
                | "svb"
                | "svmin"
                | "svmax"
                | "lvi"
                | "lvb"
                | "lvmin"
                | "lvmax"
                | "dvi"
                | "dvb"
                | "dvmin"
                | "dvmax"
        ),
        _ => false,
    }
}

fn is_css_math_function(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "calc"
            | "min"
            | "max"
            | "clamp"
            | "abs"
            | "round"
            | "mod"
            | "rem"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "pow"
            | "sqrt"
            | "hypot"
            | "log"
            | "exp"
            | "sign"
    )
}

fn validate_container_length_value(val: &CssValue, offset: usize) -> Result<(), ParseError> {
    match val {
        CssValue::Dimension { unit, .. } if is_css_length_unit(unit) => Ok(()),
        CssValue::Number(n) if *n == 0.0 => Ok(()),
        CssValue::Calc(_) => Ok(()),
        CssValue::Function { name, .. } if is_css_math_function(name) => Ok(()),
        _ => Err(ParseError::new(
            "invalid length value in `@container` size feature",
            offset,
        )),
    }
}

fn is_container_ratio_term(val: &CssValue) -> bool {
    match val {
        CssValue::Number(n) => *n >= 0.0,
        CssValue::Calc(_) => true,
        CssValue::Function { name, .. } => is_css_math_function(name),
        _ => false,
    }
}

fn validate_container_ratio_value(val: &CssValue, offset: usize) -> Result<(), ParseError> {
    match val {
        CssValue::Ratio {
            numerator,
            denominator,
        } if *numerator >= 0.0 && *denominator >= 0.0 => Ok(()),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } if matches!(
            items.as_slice(),
            [a, CssValue::Delim('/'), b]
                if is_container_ratio_term(a) && is_container_ratio_term(b)
        ) =>
        {
            Ok(())
        }
        other if is_container_ratio_term(other) => Ok(()),
        _ => Err(ParseError::new(
            "invalid ratio value in `@container` aspect-ratio feature",
            offset,
        )),
    }
}

pub(crate) fn expect_ident_value(val: &CssValue, offset: usize) -> Result<String, ParseError> {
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
        let RuleCondition::Container(list) = cond.as_ref() else {
            panic!("expected single @container condition");
        };
        assert_eq!(list.queries.len(), 1);
        assert_eq!(
            list.queries[0].condition,
            Some(ContainerCondition::Feature(ContainerFeature::Style(
                StyleCondition::Feature(StyleFeature::CustomProp {
                    name: "--a".to_owned(),
                    value: Some("1".to_owned()),
                })
            )))
        );
    }
}
