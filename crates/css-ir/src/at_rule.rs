//! CSS at-rule 条件、媒体/容器查询、`@supports`、`@property` 与 `@keyframes` AST 结构。

use std::fmt;

use crate::value::CssValue;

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

/// 单条 `@container` 规则允许的最大逗号查询分支数。
pub const MAX_CONTAINER_QUERIES_PER_LIST: usize = 64;

/// 逗号分隔的 `@container` 查询列表（任一分支命中即生效，对齐 CSS Conditional 5 `<container-query>#`）。
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerQueryList {
    /// 逗号分隔的容器查询分支列表（至少包含一条查询）。
    pub queries: Vec<ContainerQuery>,
}

/// 条件查询（`@media`/`@container`/`@supports`）允许的最大递归嵌套深度。
pub const MAX_QUERY_DEPTH: usize = 32;

/// 条件查询（`@media`/`@container`/`@supports`）允许的最大布尔运算符计数。
pub const MAX_CONDITION_OPS: usize = 64;

/// `@container style(...)` 单条样式查询特征。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StyleFeature {
    /// 自定义属性样式特征：`style(--name)`（`value: None`）或 `style(--name: value)`（`value: Some(...)`）。
    CustomProp {
        /// 自定义属性名（保留大小写，以 `--` 开头）。
        name: String,
        /// 期望匹配值；`None` 为存在性/非初始值布尔查询，`Some` 保留内部原始空白与记号分隔边界。
        value: Option<String>,
    },
    /// 标准属性样式查询或 `<general-enclosed>`（本引擎不求值，三值逻辑固定为 `Unknown`）。
    Unsupported,
}

/// `@container style(...)` 布尔条件表达式树（迭代式 `Drop`/`Clone`/`PartialEq`/`Debug`）。
pub enum StyleCondition {
    /// 单个样式特征。
    Feature(StyleFeature),
    /// `not <style-in-parens>`。
    Not(Box<StyleCondition>),
    /// 同层由 `and` 连接的合取条件。
    And(Vec<StyleCondition>),
    /// 同层由 `or` 连接的析取条件。
    Or(Vec<StyleCondition>),
}

impl Drop for StyleCondition {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Feature(_) => return,
            Self::Not(inner) => {
                let dummy = Self::And(Vec::new());
                stack.push(std::mem::replace(inner.as_mut(), dummy));
            }
            Self::And(items) | Self::Or(items) => stack.append(items),
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Feature(_) => {}
                Self::Not(inner) => {
                    let dummy = Self::And(Vec::new());
                    stack.push(std::mem::replace(inner.as_mut(), dummy));
                }
                Self::And(items) | Self::Or(items) => stack.append(items),
            }
        }
    }
}

impl Clone for StyleCondition {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit(&'a StyleCondition),
            Not,
            And(usize),
            Or(usize),
        }
        let mut frames = vec![Frame::Visit(self)];
        let mut values = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit(node) => match node {
                    Self::Feature(f) => values.push(Self::Feature(f.clone())),
                    Self::Not(inner) => {
                        frames.push(Frame::Not);
                        frames.push(Frame::Visit(inner));
                    }
                    Self::And(items) => {
                        frames.push(Frame::And(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                    Self::Or(items) => {
                        frames.push(Frame::Or(items.len()));
                        for item in items.iter().rev() {
                            frames.push(Frame::Visit(item));
                        }
                    }
                },
                Frame::Not => {
                    let inner = values.pop().unwrap_or_else(|| Self::And(Vec::new()));
                    values.push(Self::Not(Box::new(inner)));
                }
                Frame::And(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::And(items));
                }
                Frame::Or(len) => {
                    let start = values.len().saturating_sub(len);
                    let items = values.split_off(start);
                    values.push(Self::Or(items));
                }
            }
        }
        values.pop().unwrap_or_else(|| Self::And(Vec::new()))
    }
}

impl PartialEq for StyleCondition {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Self::Feature(fa), Self::Feature(fb)) => {
                    if fa != fb {
                        return false;
                    }
                }
                (Self::Not(ia), Self::Not(ib)) => stack.push((ia, ib)),
                (Self::And(va), Self::And(vb)) | (Self::Or(va), Self::Or(vb)) => {
                    if va.len() != vb.len() {
                        return false;
                    }
                    for (ia, ib) in va.iter().zip(vb.iter()).rev() {
                        stack.push((ia, ib));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl Eq for StyleCondition {}

impl fmt::Debug for StyleCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Node(&'a StyleCondition),
            Text(&'static str),
        }
        let mut stack = vec![Op::Node(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(text) => f.write_str(text)?,
                Op::Node(Self::Feature(feat)) => {
                    f.write_str("Feature(")?;
                    fmt::Debug::fmt(feat, f)?;
                    f.write_str(")")?;
                }
                Op::Node(Self::Not(inner)) => {
                    f.write_str("Not(")?;
                    stack.push(Op::Text(")"));
                    stack.push(Op::Node(inner));
                }
                Op::Node(Self::And(items)) => {
                    f.write_str("And([")?;
                    stack.push(Op::Text("])"));
                    for (idx, item) in items.iter().enumerate().rev() {
                        stack.push(Op::Node(item));
                        if idx > 0 {
                            stack.push(Op::Text(", "));
                        }
                    }
                }
                Op::Node(Self::Or(items)) => {
                    f.write_str("Or([")?;
                    stack.push(Op::Text("])"));
                    for (idx, item) in items.iter().enumerate().rev() {
                        stack.push(Op::Node(item));
                        if idx > 0 {
                            stack.push(Op::Text(", "));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
