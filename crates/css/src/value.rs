//! 符号保留的 CSS 值语法解析器。
//!
//! parse 阶段不读主题与环境（ADR-0073 不变量 1）：本模块把声明值解析成保留
//! `var()`、`currentColor`、`oklch()`、`color-mix()`、`calc()` 与列表结构的 AST，
//! 颜色代换、变量展开与定点量化留给 `zenui-style` 的 resolve 阶段。

use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken, step_delim, tokenize};

pub use crate::value_color::{
    ColorChannelSlot, check_color_legacy_comma_nfa, check_color_mix_nfa, check_color_space_nfa,
};

/// CSS-wide 关键字。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CssWideKeyword {
    /// `initial`
    Initial,
    /// `inherit`
    Inherit,
    /// `unset`
    Unset,
    /// `revert`
    Revert,
    /// `revert-layer`
    RevertLayer,
}

/// CSS 数值单位。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Unit {
    /// `px`
    Px,
    /// `pt`
    Pt,
    /// `rem`
    Rem,
    /// `em`
    Em,
    /// `fr`
    Fr,
    /// `deg`
    Deg,
    /// `rad`
    Rad,
    /// `turn`
    Turn,
    /// `grad`
    Grad,
    /// `ms`
    Ms,
    /// `s`
    S,
    /// `vw`
    Vw,
    /// `vh`
    Vh,
    /// `dvw`
    Dvw,
    /// `dvh`
    Dvh,
    /// `svw`
    Svw,
    /// `svh`
    Svh,
    /// `lvw`
    Lvw,
    /// `lvh`
    Lvh,
    /// `ch`
    Ch,
    /// `ex`
    Ex,
    /// `cap`
    Cap,
    /// `ic`
    Ic,
    /// `lh`
    Lh,
    /// `rlh`
    Rlh,
    /// `cqw`
    Cqw,
    /// `cqh`
    Cqh,
    /// `cqi`
    Cqi,
    /// `cqb`
    Cqb,
    /// `cqmin`
    Cqmin,
    /// `cqmax`
    Cqmax,
    /// 其它未专门枚举的单位名（小写）。
    Other(String),
}

impl Unit {
    /// 从单位字符串解析。
    pub fn from_css(unit: &str) -> Self {
        match unit.to_ascii_lowercase().as_str() {
            "px" => Self::Px,
            "pt" => Self::Pt,
            "rem" => Self::Rem,
            "em" => Self::Em,
            "fr" => Self::Fr,
            "deg" => Self::Deg,
            "rad" => Self::Rad,
            "turn" => Self::Turn,
            "grad" => Self::Grad,
            "ms" => Self::Ms,
            "s" => Self::S,
            "vw" => Self::Vw,
            "vh" => Self::Vh,
            "dvw" => Self::Dvw,
            "dvh" => Self::Dvh,
            "svw" => Self::Svw,
            "svh" => Self::Svh,
            "lvw" => Self::Lvw,
            "lvh" => Self::Lvh,
            "ch" => Self::Ch,
            "ex" => Self::Ex,
            "cap" => Self::Cap,
            "ic" => Self::Ic,
            "lh" => Self::Lh,
            "rlh" => Self::Rlh,
            "cqw" => Self::Cqw,
            "cqh" => Self::Cqh,
            "cqi" => Self::Cqi,
            "cqb" => Self::Cqb,
            "cqmin" => Self::Cqmin,
            "cqmax" => Self::Cqmax,
            other => Self::Other(other.to_owned()),
        }
    }

    /// 规范小写单位名。
    pub fn as_str(&self) -> &str {
        match self {
            Self::Px => "px",
            Self::Pt => "pt",
            Self::Rem => "rem",
            Self::Em => "em",
            Self::Fr => "fr",
            Self::Deg => "deg",
            Self::Rad => "rad",
            Self::Turn => "turn",
            Self::Grad => "grad",
            Self::Ms => "ms",
            Self::S => "s",
            Self::Vw => "vw",
            Self::Vh => "vh",
            Self::Dvw => "dvw",
            Self::Dvh => "dvh",
            Self::Svw => "svw",
            Self::Svh => "svh",
            Self::Lvw => "lvw",
            Self::Lvh => "lvh",
            Self::Ch => "ch",
            Self::Ex => "ex",
            Self::Cap => "cap",
            Self::Ic => "ic",
            Self::Lh => "lh",
            Self::Rlh => "rlh",
            Self::Cqw => "cqw",
            Self::Cqh => "cqh",
            Self::Cqi => "cqi",
            Self::Cqb => "cqb",
            Self::Cqmin => "cqmin",
            Self::Cqmax => "cqmax",
            Self::Other(s) => s.as_str(),
        }
    }
}

/// CSS Color 4 系统色（供 `forced-colors` 使用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemColor {
    /// `Canvas`
    Canvas,
    /// `CanvasText`
    CanvasText,
    /// `LinkText`
    LinkText,
    /// `VisitedText`
    VisitedText,
    /// `ActiveText`
    ActiveText,
    /// `ButtonFace`
    ButtonFace,
    /// `ButtonText`
    ButtonText,
    /// `ButtonBorder`
    ButtonBorder,
    /// `Field`
    Field,
    /// `FieldText`
    FieldText,
    /// `Highlight`
    Highlight,
    /// `HighlightText`
    HighlightText,
    /// `SelectedItem`
    SelectedItem,
    /// `SelectedItemText`
    SelectedItemText,
    /// `Mark`
    Mark,
    /// `MarkText`
    MarkText,
    /// `GrayText`
    GrayText,
    /// `AccentColor`
    AccentColor,
    /// `AccentColorText`
    AccentColorText,
}

impl SystemColor {
    /// 按大小写不敏感匹配 CSS Color 4 系统色名。
    pub fn from_css(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "canvas" => Some(Self::Canvas),
            "canvastext" => Some(Self::CanvasText),
            "linktext" => Some(Self::LinkText),
            "visitedtext" => Some(Self::VisitedText),
            "activetext" => Some(Self::ActiveText),
            "buttonface" => Some(Self::ButtonFace),
            "buttontext" => Some(Self::ButtonText),
            "buttonborder" => Some(Self::ButtonBorder),
            "field" => Some(Self::Field),
            "fieldtext" => Some(Self::FieldText),
            "highlight" => Some(Self::Highlight),
            "highlighttext" => Some(Self::HighlightText),
            "selecteditem" => Some(Self::SelectedItem),
            "selecteditemtext" => Some(Self::SelectedItemText),
            "mark" => Some(Self::Mark),
            "marktext" => Some(Self::MarkText),
            "graytext" => Some(Self::GrayText),
            "accentcolor" => Some(Self::AccentColor),
            "accentcolortext" => Some(Self::AccentColorText),
            _ => None,
        }
    }
}

/// `color-mix()` 插值颜色空间（覆盖 CSS Color 4 全部直角与极坐标预定义空间）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    /// `srgb`
    Srgb,
    /// `srgb-linear`
    SrgbLinear,
    /// `display-p3`
    DisplayP3,
    /// `a98-rgb`
    A98Rgb,
    /// `prophoto-rgb`
    ProphotoRgb,
    /// `rec2020`
    Rec2020,
    /// `xyz`
    Xyz,
    /// `xyz-d50`
    XyzD50,
    /// `xyz-d65`
    XyzD65,
    /// `oklab`
    Oklab,
    /// `oklch`
    Oklch,
    /// `lab`
    Lab,
    /// `lch`
    Lch,
    /// `hsl`
    Hsl,
    /// `hwb`
    Hwb,
}

impl ColorSpace {
    /// 从颜色空间名解析。
    pub fn from_css(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "srgb" => Some(Self::Srgb),
            "srgb-linear" => Some(Self::SrgbLinear),
            "display-p3" => Some(Self::DisplayP3),
            "a98-rgb" => Some(Self::A98Rgb),
            "prophoto-rgb" => Some(Self::ProphotoRgb),
            "rec2020" => Some(Self::Rec2020),
            "xyz" => Some(Self::Xyz),
            "xyz-d50" => Some(Self::XyzD50),
            "xyz-d65" => Some(Self::XyzD65),
            "oklab" => Some(Self::Oklab),
            "oklch" => Some(Self::Oklch),
            "lab" => Some(Self::Lab),
            "lch" => Some(Self::Lch),
            "hsl" => Some(Self::Hsl),
            "hwb" => Some(Self::Hwb),
            _ => None,
        }
    }

    /// 是否是极坐标颜色空间（允许 `<hue-interpolation-method>`）。
    pub const fn is_polar(self) -> bool {
        matches!(self, Self::Oklch | Self::Lch | Self::Hsl | Self::Hwb)
    }
}

/// 极坐标颜色空间在 `color-mix()` 中的色相插值方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HueInterpolationMethod {
    /// `shorter hue`（默认）
    Shorter,
    /// `longer hue`
    Longer,
    /// `increasing hue`
    Increasing,
    /// `decreasing hue`
    Decreasing,
}

impl HueInterpolationMethod {
    /// 从色相插值关键字解析。
    pub fn from_css(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "shorter" => Some(Self::Shorter),
            "longer" => Some(Self::Longer),
            "increasing" => Some(Self::Increasing),
            "decreasing" => Some(Self::Decreasing),
            _ => None,
        }
    }
}

/// `color-mix()` 中的单个色标（颜色 + 可选百分比或符号权重表达式）。
#[derive(Clone, Debug, PartialEq)]
pub struct ColorMixStop {
    /// 颜色值（可为 `var()`、`currentColor`、嵌套 `color-mix()` 或具体色）。
    pub color: CssValue,
    /// 可选百分比权重（如 `50%`、`var(--tw-shadow-alpha)`、`calc(...)`）。
    pub percentage: Option<CssValue>,
}

/// 符号保留的 CSS 颜色表达式。
#[derive(Clone, Debug, PartialEq)]
pub enum CssColor {
    /// 十六进制颜色，解码为 sRGB RGBA8。
    Hex([u8; 4]),
    /// 标准命名色（含 `transparent`），解码为 sRGB RGBA8。
    Named {
        /// 规范小写名。
        name: &'static str,
        /// sRGB RGBA8。
        rgba: [u8; 4],
    },
    /// `currentColor`。
    CurrentColor,
    /// CSS Color 4 系统色。
    System(SystemColor),
    /// `rgb(...)` / `rgba(...)`。
    Rgb {
        /// 红色分量（数字或百分比或符号表达式）。
        r: Box<CssValue>,
        /// 绿色分量。
        g: Box<CssValue>,
        /// 蓝色分量。
        b: Box<CssValue>,
        /// 可选 alpha 分量。
        alpha: Option<Box<CssValue>>,
    },
    /// `hsl(...)` / `hsla(...)`。
    Hsl {
        /// 色相。
        h: Box<CssValue>,
        /// 饱和度。
        s: Box<CssValue>,
        /// 亮度。
        l: Box<CssValue>,
        /// 可选 alpha。
        alpha: Option<Box<CssValue>>,
    },
    /// `oklch(L C H [/ alpha])`。
    Oklch {
        /// 感知亮度 `L`。
        l: Box<CssValue>,
        /// 色度 `C`。
        c: Box<CssValue>,
        /// 色相 `H`。
        h: Box<CssValue>,
        /// 可选 alpha。
        alpha: Option<Box<CssValue>>,
    },
    /// `color-mix(in <space> [<hue-interpolation-method>], <stop1>, <stop2>)`。
    ColorMix {
        /// 插值颜色空间。
        space: ColorSpace,
        /// 极坐标空间可选的色相插值方法（如 `longer hue`）。
        hue_method: Option<HueInterpolationMethod>,
        /// 第一个色标。
        left: Box<ColorMixStop>,
        /// 第二个色标。
        right: Box<ColorMixStop>,
    },
}

/// `calc()` / `min()` / `max()` / `clamp()` 数学表达式 AST。
#[derive(Clone, Debug, PartialEq)]
pub enum CalcExpr {
    /// 标量数字。
    Number(f64),
    /// 百分比。
    Percentage(f64),
    /// 带单位量。
    Dimension {
        /// 数值。
        value: f64,
        /// 单位。
        unit: Unit,
    },
    /// 自定义属性引用 `var(...)`。
    Var {
        /// 变量名（含 `--`）。
        name: String,
        /// 可选回退。
        fallback: Option<Box<CssValue>>,
        /// 可选回退的记号保真文本（保留空白与邻接边界，供 `var()` 代换进 `calc()` 等上下文复解析）。
        fallback_raw: Option<String>,
    },
    /// 取反。
    Neg(Box<CalcExpr>),
    /// 加法。
    Add(Box<CalcExpr>, Box<CalcExpr>),
    /// 减法。
    Sub(Box<CalcExpr>, Box<CalcExpr>),
    /// 乘法。
    Mul(Box<CalcExpr>, Box<CalcExpr>),
    /// 除法。
    Div(Box<CalcExpr>, Box<CalcExpr>),
    /// `min(...)`
    Min(Vec<CalcExpr>),
    /// `max(...)`
    Max(Vec<CalcExpr>),
    /// `clamp(min, preferred, max)`
    Clamp(Box<CalcExpr>, Box<CalcExpr>, Box<CalcExpr>),
}

/// 列表分隔方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListSeparator {
    /// 空白分隔（如 `1px solid red`）。
    Space,
    /// 逗号分隔（如多层 `box-shadow` 或字体回退链）。
    Comma,
}

/// 符号保留的 CSS 声明值。
#[derive(Clone, Debug, PartialEq)]
pub enum CssValue {
    /// 空值（例如 `--tw-empty:;`）。
    Empty,
    /// CSS-wide 关键字。
    Wide(CssWideKeyword),
    /// 标识符关键字（如 `flex`、`auto`、`solid`、`none`）。
    Ident(String),
    /// 引号字符串（如 `content: ""`）。
    String(String),
    /// 无单位数值。
    Number(f64),
    /// 百分比（`50%` 存 `50.0`）。
    Percentage(f64),
    /// 带单位数值。
    Dimension {
        /// 数值。
        value: f64,
        /// 单位。
        unit: Unit,
    },
    /// 颜色值。
    Color(CssColor),
    /// `var(--name[, fallback])`。
    Var {
        /// 自定义属性名（含 `--`）。
        name: String,
        /// 可选回退值。
        fallback: Option<Box<CssValue>>,
        /// 可选回退值的记号保真文本（保留空白与邻接边界，避免 `1px+2px` 与 `1px + 2px` 合流）。
        fallback_raw: Option<String>,
    },
    /// 数学函数表达式（`calc`/`min`/`max`/`clamp`）。
    Calc(CalcExpr),
    /// 比例值（例如 `16 / 9`）。
    Ratio {
        /// 分子。
        numerator: f64,
        /// 分母。
        denominator: f64,
    },
    /// 其它 CSS 函数（渐变、变换、滤镜、`repeat()`、`minmax()`、`cubic-bezier()` 等）。
    Function {
        /// 小写函数名。
        name: String,
        /// 按逗号或空白组织的参数列表。
        args: Vec<CssValue>,
    },
    /// 空白或逗号分隔的值列表。
    List {
        /// 分隔符。
        separator: ListSeparator,
        /// 列表元素。
        items: Vec<CssValue>,
    },
    /// 单个未归类的标点（例如 `/` 分隔符用于 `font-size/line-height` 或 `grid-column: 1 / 3`）。
    Delim(char),
    /// 非十六进制颜色的 `#name` 哈希记号（如 `url(#icon)` 或自定义属性中的符号引用）。
    Hash(String),
    /// 保留括号边界的 `(...)` 分组块（避免裸分组在标准属性校验中被静默剥离）。
    ParenBlock(Box<CssValue>),
    /// 保留方括号边界的 `[...]` 分组块（如自定义属性或未来网格线名，避免在标准属性中被剥离）。
    BracketBlock(Box<CssValue>),
    /// 保留合法 `<declaration-value>` 原始记号流的任意自定义属性值（例如 `{ color: red; }`、`@foo`、`a: b`）；
    /// 标准属性解析永不回退到此变体，且标准属性能力校验对此闭默认拒绝。
    RawTokens(String),
}

/// CSS 值表达式允许的最大嵌套深度（括号/函数/`calc()`），防止病态输入引发栈溢出。
pub const MAX_VALUE_DEPTH: usize = 64;

/// 单个 `calc()` 表达式允许的最大运算符总数，防止长链 `1 + 1 + …` 构造深层左递归栈溢出。
pub const MAX_CALC_OPS: usize = 64;

/// 解析一条 CSS 声明的值部分（不含末尾 `!important`）。
///
/// # Errors
///
/// 词法非法、括号未闭合、嵌套超限或 `var()` / `oklch()` / `color-mix()` / `calc()` 参数格式错误时
/// 返回 [`ParseError`]。
pub fn parse_value(input: &str) -> Result<CssValue, ParseError> {
    let tokens = tokenize(input)?;
    parse_value_tokens(&tokens)
}

/// 将原始 CSS 值片段规范化为保留记号邻接与空白边界的文本。
///
/// 注释与连续空白会按 CSS 词法折叠，但记号之间是否存在空白（例如 `1px+2px` 与 `1px + 2px`）
/// 以及首尾空白都会被无损保留，供自定义属性与 `var()` 回退值在 resolve 阶段代换复解析。
///
/// # Errors
///
/// 输入词法非法（如未闭合字符串或注释）时返回 [`ParseError`]。
pub fn canonicalize_raw_tokens(input: &str) -> Result<String, ParseError> {
    let tokens = tokenize(input)?;
    Ok(crate::at_rule::render_tokens_raw(&tokens))
}

/// 直接解析词法单元序列为 [`CssValue`]。
///
/// # Errors
///
/// 同 [`parse_value`]。
pub fn parse_value_tokens(tokens: &[SpannedToken]) -> Result<CssValue, ParseError> {
    parse_value_tokens_depth(tokens, 0)
}

fn parse_value_tokens_depth(tokens: &[SpannedToken], depth: usize) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS value nesting exceeds maximum depth",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Ok(CssValue::Empty);
    }
    let comma_groups = split_top_level_commas(trimmed)?;
    if comma_groups.len() > 1 {
        let mut items = Vec::with_capacity(comma_groups.len());
        for group in comma_groups {
            items.push(parse_space_list_depth(group, depth)?);
        }
        return Ok(CssValue::List {
            separator: ListSeparator::Comma,
            items,
        });
    }
    parse_space_list_depth(comma_groups[0], depth)
}

/// 尝试将十六进制字符串（不含 `#`）解码为 sRGB RGBA8。
pub fn parse_hex_color(hex: &str) -> Option<[u8; 4]> {
    let b = hex.as_bytes();
    let nibble = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let byte = |hi: u8, lo: u8| -> Option<u8> { Some((nibble(hi)? << 4) | nibble(lo)?) };
    match b.len() {
        3 => Some([byte(b[0], b[0])?, byte(b[1], b[1])?, byte(b[2], b[2])?, 255]),
        4 => Some([
            byte(b[0], b[0])?,
            byte(b[1], b[1])?,
            byte(b[2], b[2])?,
            byte(b[3], b[3])?,
        ]),
        6 => Some([byte(b[0], b[1])?, byte(b[2], b[3])?, byte(b[4], b[5])?, 255]),
        8 => Some([
            byte(b[0], b[1])?,
            byte(b[2], b[3])?,
            byte(b[4], b[5])?,
            byte(b[6], b[7])?,
        ]),
        _ => None,
    }
}

/// 按 CSS Color 4 匹配全部 148 个标准命名色与 `transparent`。
pub fn lookup_named_color(name: &str) -> Option<(&'static str, [u8; 4])> {
    crate::named_colors::lookup_named_color(name)
}

/// 按规范名查找标准命名色在只读表中的紧凑下标（供紧凑声明无损保留命名色拼写）。
pub fn lookup_named_color_index(name: &str) -> Option<u8> {
    crate::named_colors::lookup_named_color_index(name)
}

/// 按紧凑下标取回标准命名色的规范名与 sRGB RGBA8。
pub fn named_color_by_index(index: u8) -> Option<(&'static str, [u8; 4])> {
    crate::named_colors::named_color_by_index(index)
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

pub(crate) fn split_top_level_commas(
    tokens: &[SpannedToken],
) -> Result<Vec<&[SpannedToken]>, ParseError> {
    let mut parts = Vec::new();
    let mut stack = Vec::new();
    let mut start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if matches!(tok.token, CssToken::Comma) && stack.is_empty() {
            parts.push(trim_ws(&tokens[start..idx]));
            start = idx + 1;
            continue;
        }
        step_delim(&mut stack, &tok.token).map_err(|msg| ParseError::new(msg, tok.span.offset))?;
    }
    if !stack.is_empty() {
        return Err(ParseError::new(
            "unterminated delimiter in CSS value",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    parts.push(trim_ws(&tokens[start..]));
    Ok(parts)
}

pub(crate) fn parse_space_list_depth(
    tokens: &[SpannedToken],
    depth: usize,
) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS value nesting exceeds maximum depth",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    let tokens = trim_ws(tokens);
    if tokens.is_empty() {
        return Ok(CssValue::Empty);
    }
    let mut items = Vec::new();
    let mut pos = 0usize;
    while pos < tokens.len() {
        if matches!(tokens[pos].token, CssToken::Whitespace) {
            pos += 1;
            continue;
        }
        let item = parse_component_depth(tokens, &mut pos, depth)?;
        items.push(item);
    }
    // 识别 `number / number` 比例语法（例如 `aspect-ratio: 16 / 9`）。
    if items.len() == 3
        && let (CssValue::Number(num), CssValue::Delim('/'), CssValue::Number(den)) =
            (&items[0], &items[1], &items[2])
    {
        return Ok(CssValue::Ratio {
            numerator: *num,
            denominator: *den,
        });
    }
    if items.len() == 1 {
        Ok(items.into_iter().next().expect("checked length 1"))
    } else {
        Ok(CssValue::List {
            separator: ListSeparator::Space,
            items,
        })
    }
}

pub(crate) fn parse_component_depth(
    tokens: &[SpannedToken],
    pos: &mut usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let tok = &tokens[*pos];
    match &tok.token {
        CssToken::Ident(name) => {
            *pos += 1;
            Ok(classify_ident(name))
        }
        CssToken::String(s) => {
            *pos += 1;
            Ok(CssValue::String(s.clone()))
        }
        CssToken::Url(s) => {
            *pos += 1;
            Ok(CssValue::Function {
                name: "url".to_owned(),
                args: vec![CssValue::String(s.clone())],
            })
        }
        CssToken::Number { value, .. } => {
            *pos += 1;
            Ok(CssValue::Number(*value))
        }
        CssToken::Percentage { value, .. } => {
            *pos += 1;
            Ok(CssValue::Percentage(*value))
        }
        CssToken::Dimension { value, unit, .. } => {
            *pos += 1;
            Ok(CssValue::Dimension {
                value: *value,
                unit: Unit::from_css(unit),
            })
        }
        CssToken::Hash { value, .. } => {
            *pos += 1;
            if let Some(rgba) = parse_hex_color(value) {
                Ok(CssValue::Color(CssColor::Hex(rgba)))
            } else {
                Ok(CssValue::Hash(value.clone()))
            }
        }
        CssToken::Function(name) => {
            let fn_offset = tok.span.offset;
            let lower = name.to_ascii_lowercase();
            *pos += 1;
            let inner = take_paren_slice(tokens, pos, fn_offset)?;
            parse_function_depth(&lower, inner, fn_offset, depth + 1)
        }
        CssToken::Delim(ch) => {
            *pos += 1;
            Ok(CssValue::Delim(*ch))
        }
        CssToken::LeftParen => {
            let offset = tok.span.offset;
            *pos += 1;
            let inner = take_paren_slice(tokens, pos, offset)?;
            Ok(CssValue::ParenBlock(Box::new(parse_value_tokens_depth(
                inner,
                depth + 1,
            )?)))
        }
        CssToken::LeftBracket => {
            let offset = tok.span.offset;
            *pos += 1;
            let inner = take_bracket_slice(tokens, pos, offset)?;
            Ok(CssValue::BracketBlock(Box::new(parse_value_tokens_depth(
                inner,
                depth + 1,
            )?)))
        }
        other => Err(ParseError::new(
            format!("unexpected token `{other:?}` in CSS value"),
            tok.span.offset,
        )),
    }
}

fn classify_ident(name: &str) -> CssValue {
    match name.to_ascii_lowercase().as_str() {
        "initial" => CssValue::Wide(CssWideKeyword::Initial),
        "inherit" => CssValue::Wide(CssWideKeyword::Inherit),
        "unset" => CssValue::Wide(CssWideKeyword::Unset),
        "revert" => CssValue::Wide(CssWideKeyword::Revert),
        "revert-layer" => CssValue::Wide(CssWideKeyword::RevertLayer),
        "currentcolor" => CssValue::Color(CssColor::CurrentColor),
        _ => {
            if let Some(sys) = SystemColor::from_css(name) {
                CssValue::Color(CssColor::System(sys))
            } else if let Some((canonical, rgba)) = lookup_named_color(name) {
                CssValue::Color(CssColor::Named {
                    name: canonical,
                    rgba,
                })
            } else {
                CssValue::Ident(name.to_owned())
            }
        }
    }
}

fn take_paren_slice<'a>(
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
        "unterminated `(` in CSS value",
        open_offset,
    ))
}

fn take_bracket_slice<'a>(
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    open_offset: usize,
) -> Result<&'a [SpannedToken], ParseError> {
    let start = *pos;
    let mut stack = vec![DelimKind::Bracket];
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
        "unterminated `[` in CSS value",
        open_offset,
    ))
}

fn parse_function_depth(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS value nesting exceeds maximum depth",
            offset,
        ));
    }
    match name {
        "url" => parse_url_function(inner, offset),
        "var" => parse_var_depth(inner, offset, depth),
        "calc" => Ok(CssValue::Calc(parse_calc_expr_depth(inner, offset, depth)?)),
        "min" => {
            let parts = split_top_level_commas(inner)?;
            let mut exprs = Vec::with_capacity(parts.len());
            for part in parts {
                exprs.push(parse_calc_expr_depth(part, offset, depth)?);
            }
            Ok(CssValue::Calc(CalcExpr::Min(exprs)))
        }
        "max" => {
            let parts = split_top_level_commas(inner)?;
            let mut exprs = Vec::with_capacity(parts.len());
            for part in parts {
                exprs.push(parse_calc_expr_depth(part, offset, depth)?);
            }
            Ok(CssValue::Calc(CalcExpr::Max(exprs)))
        }
        "clamp" => {
            let parts = split_top_level_commas(inner)?;
            if parts.len() != 3 {
                return Err(ParseError::new(
                    "`clamp()` expects exactly 3 arguments",
                    offset,
                ));
            }
            Ok(CssValue::Calc(CalcExpr::Clamp(
                Box::new(parse_calc_expr_depth(parts[0], offset, depth)?),
                Box::new(parse_calc_expr_depth(parts[1], offset, depth)?),
                Box::new(parse_calc_expr_depth(parts[2], offset, depth)?),
            )))
        }
        "rgb" | "rgba" => crate::value_color::parse_rgb_or_var(name, inner, offset, depth),
        "hsl" | "hsla" => crate::value_color::parse_hsl_or_var(name, inner, offset, depth),
        "oklch" => crate::value_color::parse_oklch_or_var(inner, offset, depth),
        "color-mix" => crate::value_color::parse_color_mix_or_var(inner, offset, depth),
        _ => parse_generic_function_args(name, inner, offset, depth),
    }
}

pub(crate) fn parse_generic_function_args(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let parts = split_top_level_commas(inner)?;
    if parts.len() == 1 && trim_ws(parts[0]).is_empty() {
        return Ok(CssValue::Function {
            name: name.to_owned(),
            args: Vec::new(),
        });
    }
    let mut args = Vec::with_capacity(parts.len());
    for part in parts {
        if trim_ws(part).is_empty() {
            return Err(ParseError::new(
                format!("empty comma-separated argument in `{name}()`"),
                offset,
            ));
        }
        args.push(parse_space_list_depth(part, depth)?);
    }
    Ok(CssValue::Function {
        name: name.to_owned(),
        args,
    })
}

/// 解析加引号的 `url("...")`（未加引号的 `url(...)` 已由词法器产出为 `CssToken::Url`）。
fn parse_url_function(inner: &[SpannedToken], offset: usize) -> Result<CssValue, ParseError> {
    let trimmed = trim_ws(inner);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `url()` argument", offset));
    }
    if let [
        SpannedToken {
            token: CssToken::String(s),
            ..
        },
    ] = trimmed
    {
        return Ok(CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String(s.clone())],
        });
    }
    Err(ParseError::new(
        "invalid `url()` argument (expected a single quoted string)",
        trimmed[0].span.offset,
    ))
}

fn push_delim_bounded(
    stack: &mut Vec<(DelimKind, usize)>,
    tok: &SpannedToken,
    base_depth: usize,
) -> Result<bool, ParseError> {
    let open = match tok.token {
        CssToken::LeftParen | CssToken::Function(_) => Some(DelimKind::Paren),
        CssToken::LeftBracket => Some(DelimKind::Bracket),
        CssToken::LeftBrace => Some(DelimKind::Brace),
        _ => None,
    };
    if let Some(kind) = open {
        if base_depth + stack.len() >= MAX_VALUE_DEPTH {
            return Err(ParseError::new(
                "CSS declaration value nesting exceeds maximum depth",
                tok.span.offset,
            ));
        }
        stack.push((kind, tok.span.offset));
        return Ok(true);
    }
    let close = match tok.token {
        CssToken::RightParen => Some((DelimKind::Paren, ')')),
        CssToken::RightBracket => Some((DelimKind::Bracket, ']')),
        CssToken::RightBrace => Some((DelimKind::Brace, '}')),
        _ => None,
    };
    if let Some((expected, ch)) = close {
        if stack.pop().map(|(k, _)| k) != Some(expected) {
            return Err(ParseError::new(
                format!("unexpected `{ch}` in CSS declaration value"),
                tok.span.offset,
            ));
        }
        return Ok(true);
    }
    Ok(false)
}

/// 校验任意 `<declaration-value>` 记号流（用于自定义属性、`var()` 回退值与 `@property initial-value`）：
/// 要求 `()`/`[]`/`{}` 严格平衡且不超过最大嵌套深度、顶层不含 `;` 或 `!`，
/// 并且内部任意嵌套的 `var(...)` 均满足 `<custom-property-name> [ , <declaration-value>? ]?`
///（当 `allow_var` 为 `false` 时，如 `@property initial-value`，禁止出现 `var(...)`）。
pub(crate) fn validate_declaration_value_tokens(
    tokens: &[SpannedToken],
    initial_depth: usize,
    allow_var: bool,
) -> Result<(), ParseError> {
    let mut stack: Vec<(DelimKind, usize)> = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if let CssToken::Function(name) = &tok.token
            && name.eq_ignore_ascii_case("var")
        {
            if !allow_var {
                return Err(ParseError::new(
                    "`var()` is not allowed in `@property` `initial-value`",
                    tok.span.offset,
                ));
            }
            let next_depth = initial_depth + stack.len() + 1;
            if next_depth > MAX_VALUE_DEPTH {
                return Err(ParseError::new(
                    "CSS declaration value nesting exceeds maximum depth",
                    tok.span.offset,
                ));
            }
            let mut inner_stack = vec![(DelimKind::Paren, tok.span.offset)];
            let mut scan = idx + 1;
            while scan < tokens.len() && !inner_stack.is_empty() {
                push_delim_bounded(&mut inner_stack, &tokens[scan], initial_depth + stack.len())?;
                scan += 1;
            }
            if let Some((_, open_offset)) = inner_stack.last() {
                return Err(ParseError::new("unterminated `var(`", *open_offset));
            }
            let inner = &tokens[idx + 1..scan - 1];
            let Some(name_idx) = inner
                .iter()
                .position(|t| !matches!(t.token, CssToken::Whitespace))
            else {
                return Err(ParseError::new(
                    "`var()` expects a custom property name",
                    tok.span.offset,
                ));
            };
            let SpannedToken {
                token: CssToken::Ident(var_name),
                span: var_span,
            } = &inner[name_idx]
            else {
                return Err(ParseError::new(
                    "`var()` expects a custom property name",
                    inner[name_idx].span.offset,
                ));
            };
            if !var_name.starts_with("--") || var_name.len() < 3 {
                return Err(ParseError::new(
                    format!("invalid custom property name `{var_name}` in `var()`"),
                    var_span.offset,
                ));
            }
            let after_name = &inner[name_idx + 1..];
            if let Some(rel_comma) = after_name
                .iter()
                .position(|t| !matches!(t.token, CssToken::Whitespace))
            {
                if !matches!(after_name[rel_comma].token, CssToken::Comma) {
                    return Err(ParseError::new(
                        "expected `,` or `)` after custom property name in `var()`",
                        after_name[rel_comma].span.offset,
                    ));
                }
                validate_declaration_value_tokens(
                    &after_name[rel_comma + 1..],
                    next_depth,
                    allow_var,
                )?;
            }
            idx = scan;
            continue;
        }
        if !push_delim_bounded(&mut stack, tok, initial_depth)? {
            match tok.token {
                CssToken::Semicolon if stack.is_empty() => {
                    return Err(ParseError::new(
                        "unexpected top-level `;` in CSS declaration value",
                        tok.span.offset,
                    ));
                }
                CssToken::Delim('!') if stack.is_empty() => {
                    return Err(ParseError::new(
                        "unexpected top-level `!` in CSS declaration value",
                        tok.span.offset,
                    ));
                }
                _ => {}
            }
        }
        idx += 1;
    }
    if let Some((_, open_offset)) = stack.last() {
        return Err(ParseError::new(
            "unterminated delimiter in CSS declaration value",
            *open_offset,
        ));
    }
    Ok(())
}

fn parse_var_depth(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let Some(name_idx) = inner
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
    else {
        return Err(ParseError::new(
            "`var()` expects a custom property name",
            offset,
        ));
    };
    let SpannedToken {
        token: CssToken::Ident(name),
        span,
    } = &inner[name_idx]
    else {
        return Err(ParseError::new(
            "`var()` expects a custom property name",
            inner[name_idx].span.offset,
        ));
    };
    if !name.starts_with("--") || name.len() < 3 {
        return Err(ParseError::new(
            format!("invalid custom property name `{name}` in `var()`"),
            span.offset,
        ));
    }
    let after_name = &inner[name_idx + 1..];
    let Some(rel_comma) = after_name
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
    else {
        return Ok(CssValue::Var {
            name: name.clone(),
            fallback: None,
            fallback_raw: None,
        });
    };
    if !matches!(after_name[rel_comma].token, CssToken::Comma) {
        return Err(ParseError::new(
            "expected `,` or `)` after custom property name in `var()`",
            after_name[rel_comma].span.offset,
        ));
    }
    let fb_tokens = &after_name[rel_comma + 1..];
    // `var()` 回退值在 CSS Custom Properties 中是任意 `<declaration-value>?`：
    // 先校验无顶层 `;`/`!`、分组平衡且内部嵌套 `var()` 同样合法，再优先结构化解析，无法归类为常规值 AST 时保留为 `RawTokens`。
    validate_declaration_value_tokens(fb_tokens, depth + 1, true)?;
    let fallback_raw = crate::at_rule::render_tokens_raw(fb_tokens);
    let fallback = match parse_value_tokens_depth(fb_tokens, depth + 1) {
        Ok(v) => v,
        Err(_) => CssValue::RawTokens(fallback_raw.clone()),
    };
    Ok(CssValue::Var {
        name: name.clone(),
        fallback: Some(Box::new(fallback)),
        fallback_raw: Some(fallback_raw),
    })
}

fn parse_calc_expr_depth(
    tokens: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CalcExpr, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS calc nesting exceeds maximum depth",
            offset,
        ));
    }
    let mut parser = CalcParser {
        tokens,
        pos: 0,
        depth,
        ops: 0,
    };
    let expr = parser.parse_sum(offset)?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token `{:?}` in calc expression", tok.token),
            tok.span.offset,
        ));
    }
    Ok(expr)
}

struct CalcParser<'a> {
    tokens: &'a [SpannedToken],
    pos: usize,
    depth: usize,
    ops: usize,
}

impl<'a> CalcParser<'a> {
    fn bump_op(&mut self, offset: usize) -> Result<(), ParseError> {
        self.ops += 1;
        if self.ops > MAX_CALC_OPS {
            return Err(ParseError::new(
                "CSS calc expression exceeds maximum operator count",
                offset,
            ));
        }
        Ok(())
    }

    fn peek(&self) -> Option<&'a SpannedToken> {
        self.tokens.get(self.pos)
    }

    fn skip_ws(&mut self) {
        while matches!(
            self.peek(),
            Some(SpannedToken {
                token: CssToken::Whitespace,
                ..
            })
        ) {
            self.pos += 1;
        }
    }

    fn parse_sum(&mut self, offset: usize) -> Result<CalcExpr, ParseError> {
        let mut lhs = self.parse_product(offset)?;
        loop {
            let before_ws = self.pos;
            self.skip_ws();
            let had_leading_ws = self.pos > before_ws;
            match self.peek().map(|t| &t.token) {
                Some(CssToken::Delim(op @ ('+' | '-'))) => {
                    let op = *op;
                    let op_offset = self.peek().map_or(offset, |t| t.span.offset);
                    // CSS Values 4：二元 `+` 与 `-` 两侧都必须有空白。
                    if !had_leading_ws {
                        return Err(ParseError::new(
                            format!("`{op}` in `calc()` requires surrounding whitespace"),
                            op_offset,
                        ));
                    }
                    self.bump_op(offset)?;
                    self.pos += 1;
                    let after_ws = self.pos;
                    self.skip_ws();
                    if self.pos == after_ws {
                        return Err(ParseError::new(
                            format!("`{op}` in `calc()` requires surrounding whitespace"),
                            op_offset,
                        ));
                    }
                    let rhs = self.parse_product(offset)?;
                    lhs = if op == '+' {
                        CalcExpr::Add(Box::new(lhs), Box::new(rhs))
                    } else {
                        CalcExpr::Sub(Box::new(lhs), Box::new(rhs))
                    };
                }
                _ => {
                    self.pos = before_ws;
                    break;
                }
            }
        }
        Ok(lhs)
    }

    fn parse_product(&mut self, offset: usize) -> Result<CalcExpr, ParseError> {
        let mut lhs = self.parse_atom(offset)?;
        loop {
            let saved = self.pos;
            self.skip_ws();
            match self.peek().map(|t| &t.token) {
                Some(CssToken::Delim('*')) => {
                    self.bump_op(offset)?;
                    self.pos += 1;
                    let rhs = self.parse_atom(offset)?;
                    lhs = CalcExpr::Mul(Box::new(lhs), Box::new(rhs));
                }
                Some(CssToken::Delim('/')) => {
                    self.bump_op(offset)?;
                    self.pos += 1;
                    let rhs = self.parse_atom(offset)?;
                    lhs = CalcExpr::Div(Box::new(lhs), Box::new(rhs));
                }
                _ => {
                    // 未匹配 `*`/`/` 时恢复到空白前，确保上层 `parse_sum` 能检测到 `+`/`-` 左侧空白。
                    self.pos = saved;
                    break;
                }
            }
        }
        Ok(lhs)
    }

    fn parse_atom(&mut self, offset: usize) -> Result<CalcExpr, ParseError> {
        self.skip_ws();
        let Some(tok) = self.peek() else {
            return Err(ParseError::new(
                "expected operand in calc expression",
                offset,
            ));
        };
        let tok_offset = tok.span.offset;
        match &tok.token {
            CssToken::Number { value, .. } => {
                let v = *value;
                self.pos += 1;
                Ok(CalcExpr::Number(v))
            }
            CssToken::Ident(name) => {
                let lower = name.to_ascii_lowercase();
                let val = match lower.as_str() {
                    "infinity" => f64::INFINITY,
                    "-infinity" => f64::NEG_INFINITY,
                    "nan" => f64::NAN,
                    "pi" => std::f64::consts::PI,
                    "e" => std::f64::consts::E,
                    _ => {
                        return Err(ParseError::new(
                            format!("unexpected identifier `{name}` in calc expression"),
                            tok_offset,
                        ));
                    }
                };
                self.pos += 1;
                Ok(CalcExpr::Number(val))
            }
            CssToken::Percentage { value, .. } => {
                let v = *value;
                self.pos += 1;
                Ok(CalcExpr::Percentage(v))
            }
            CssToken::Dimension { value, unit, .. } => {
                let v = *value;
                let u = Unit::from_css(unit);
                self.pos += 1;
                Ok(CalcExpr::Dimension { value: v, unit: u })
            }
            CssToken::LeftParen => {
                self.pos += 1;
                let inner = take_paren_slice(self.tokens, &mut self.pos, tok_offset)?;
                parse_calc_expr_depth(inner, tok_offset, self.depth + 1)
            }
            CssToken::Function(name) => {
                let lower = name.to_ascii_lowercase();
                self.pos += 1;
                let inner = take_paren_slice(self.tokens, &mut self.pos, tok_offset)?;
                match lower.as_str() {
                    "calc" => parse_calc_expr_depth(inner, tok_offset, self.depth + 1),
                    "var" => match parse_var_depth(inner, tok_offset, self.depth + 1)? {
                        CssValue::Var {
                            name,
                            fallback,
                            fallback_raw,
                        } => Ok(CalcExpr::Var {
                            name,
                            fallback,
                            fallback_raw,
                        }),
                        _ => unreachable!(),
                    },
                    "min" => {
                        let parts = split_top_level_commas(inner)?;
                        let mut exprs = Vec::with_capacity(parts.len());
                        for part in parts {
                            exprs.push(parse_calc_expr_depth(part, tok_offset, self.depth + 1)?);
                        }
                        Ok(CalcExpr::Min(exprs))
                    }
                    "max" => {
                        let parts = split_top_level_commas(inner)?;
                        let mut exprs = Vec::with_capacity(parts.len());
                        for part in parts {
                            exprs.push(parse_calc_expr_depth(part, tok_offset, self.depth + 1)?);
                        }
                        Ok(CalcExpr::Max(exprs))
                    }
                    "clamp" => {
                        let parts = split_top_level_commas(inner)?;
                        if parts.len() != 3 {
                            return Err(ParseError::new(
                                "`clamp()` expects exactly 3 arguments",
                                tok_offset,
                            ));
                        }
                        Ok(CalcExpr::Clamp(
                            Box::new(parse_calc_expr_depth(parts[0], tok_offset, self.depth + 1)?),
                            Box::new(parse_calc_expr_depth(parts[1], tok_offset, self.depth + 1)?),
                            Box::new(parse_calc_expr_depth(parts[2], tok_offset, self.depth + 1)?),
                        ))
                    }
                    other => Err(ParseError::new(
                        format!("unsupported function `{other}()` inside calc()"),
                        tok_offset,
                    )),
                }
            }
            other => Err(ParseError::new(
                format!("unexpected token `{other:?}` in calc expression"),
                tok_offset,
            )),
        }
    }
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
