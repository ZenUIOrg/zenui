//! 符号保留的 CSS 值语法解析器。
//!
//! parse 阶段不读主题与环境（ADR-0073 不变量 1）：本模块把声明值解析成保留
//! `var()`、`currentColor`、`oklch()`、`color-mix()`、`calc()`（含 CSS Values 4
//! `round()`/`mod()`/`rem()`/`sin()` 等数学函数）与列表结构的 AST，
//! 颜色代换、变量展开与定点量化留给 `zenui-style` 的 resolve 阶段。

use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken, step_delim, tokenize};

pub use crate::value_color::{
    ColorChannelSlot, check_color_legacy_comma_nfa, check_color_mix_nfa, check_color_space_nfa,
    check_relative_color_math_fn,
};
pub(crate) use crate::value_subst::{
    parse_attr_depth, parse_var_depth, tokens_contain_var_or_attr,
};
pub use crate::value_subst::{validate_declaration_value_str, validate_declaration_value_tokens};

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
    /// 按大小写不敏感匹配 CSS Color 4 系统色名（含 Appendix A 规定的 23 个已弃用系统色别名）。
    pub fn from_css(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "canvas" | "activecaption" | "appworkspace" | "background" | "inactivecaption"
            | "infobackground" | "menu" | "scrollbar" | "window" => Some(Self::Canvas),
            "canvastext" | "activeborder" | "captiontext" | "inactiveborder" | "infotext"
            | "menutext" | "threeddarkshadow" | "threedhighlight" | "threedlightshadow"
            | "threedshadow" | "windowframe" | "windowtext" => Some(Self::CanvasText),
            "linktext" => Some(Self::LinkText),
            "visitedtext" => Some(Self::VisitedText),
            "activetext" => Some(Self::ActiveText),
            "buttonface" | "buttonhighlight" | "buttonshadow" | "threedface" => {
                Some(Self::ButtonFace)
            }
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
            "graytext" | "inactivecaptiontext" => Some(Self::GrayText),
            "accentcolor" => Some(Self::AccentColor),
            "accentcolortext" => Some(Self::AccentColorText),
            _ => None,
        }
    }
    /// 返回 CSS Color 4 系统色的规范小写名。
    pub const fn canonical_lower(self) -> &'static str {
        match self {
            Self::Canvas => "canvas",
            Self::CanvasText => "canvastext",
            Self::LinkText => "linktext",
            Self::VisitedText => "visitedtext",
            Self::ActiveText => "activetext",
            Self::ButtonFace => "buttonface",
            Self::ButtonText => "buttontext",
            Self::ButtonBorder => "buttonborder",
            Self::Field => "field",
            Self::FieldText => "fieldtext",
            Self::Highlight => "highlight",
            Self::HighlightText => "highlighttext",
            Self::SelectedItem => "selecteditem",
            Self::SelectedItemText => "selecteditemtext",
            Self::Mark => "mark",
            Self::MarkText => "marktext",
            Self::GrayText => "graytext",
            Self::AccentColor => "accentcolor",
            Self::AccentColorText => "accentcolortext",
        }
    }

    /// 判断源文本是否使用了 CSS Color 4 Appendix A 已弃用的系统色别名（例如 `ActiveBorder`、`ThreeDFace`）。
    ///
    /// 现代 19 个系统色在任意 ASCII 大小写下均返回 `false`。
    pub fn is_deprecated_css_name(self, raw: Option<&str>) -> bool {
        raw.is_some_and(|r| !r.eq_ignore_ascii_case(self.canonical_lower()))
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
pub enum CssColor {
    /// 十六进制颜色，解码为 sRGB RGBA8。
    Hex([u8; 4]),
    /// 标准命名色（含 `transparent`），解码为 sRGB RGBA8。
    Named {
        /// 规范小写名。
        name: &'static str,
        /// sRGB RGBA8。
        rgba: [u8; 4],
        /// 当原始拼写与规范小写名不同时保留原始 ASCII 大小写。
        raw: Option<Box<str>>,
    },
    /// `currentColor`（非全小写拼写时保留原始 ASCII 大小写）。
    CurrentColor(Option<Box<str>>),
    /// CSS Color 4 系统色。
    System {
        /// 系统色枚举。
        color: SystemColor,
        /// 当原始拼写与规范小写名不同时保留原始 ASCII 大小写。
        raw: Option<Box<str>>,
    },
    /// Chrome/WebKit 遗留链接色关键字（`-webkit-link` / `-webkit-activelink`，随 `color-scheme` 变化，
    /// 不属于强制配色保留的系统色）。
    WebkitLink {
        /// `false` 表示 `-webkit-link`，`true` 表示 `-webkit-activelink`。
        active: bool,
        /// 当原始拼写与规范小写名不同时保留原始 ASCII 大小写。
        raw: Option<Box<str>>,
    },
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
        /// 是否采用传统逗号语法（决定非相对 `hsl()` 是否将饱和度与亮度上限钳制在 `100%`）。
        legacy_comma: bool,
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

impl CssColor {
    /// 若颜色来自单个标识符（命名色、`currentColor` 或系统色），返回保留原始 ASCII 大小写的源标识符文本。
    pub fn ident_text(&self) -> Option<&str> {
        match self {
            Self::Named { name, raw, .. } => Some(raw.as_deref().unwrap_or(name)),
            Self::CurrentColor(raw) => Some(raw.as_deref().unwrap_or("currentcolor")),
            Self::System { color, raw } => {
                Some(raw.as_deref().unwrap_or_else(|| color.canonical_lower()))
            }
            Self::WebkitLink { active, raw } => Some(raw.as_deref().unwrap_or(if *active {
                "-webkit-activelink"
            } else {
                "-webkit-link"
            })),
            _ => None,
        }
    }
}

/// CSS Values 4 数学函数的单个参数（`round()` 舍入策略关键字或子数学表达式）。
#[derive(Clone, Debug, PartialEq)]
pub enum CalcMathArg {
    /// `round()` 舍入策略关键字（`nearest` / `up` / `down` / `to-zero`）。
    Keyword(String),
    /// 数学子表达式。
    Expr(CalcExpr),
}

/// CSS Values 4 `calc()` 数学常量关键字（与溢出数字字面量严格区分）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CalcConst {
    /// `infinity`
    Infinity,
    /// `-infinity`
    NegInfinity,
    /// `NaN`
    NaN,
    /// `pi`
    Pi,
    /// `e`
    E,
}

impl CalcConst {
    /// 常量对应的 `f64` 数值。
    pub const fn value(self) -> f64 {
        match self {
            Self::Infinity => f64::INFINITY,
            Self::NegInfinity => f64::NEG_INFINITY,
            Self::NaN => f64::NAN,
            Self::Pi => std::f64::consts::PI,
            Self::E => std::f64::consts::E,
        }
    }
}

/// `calc()` / `min()` / `max()` / `clamp()` 及 CSS Values 4 数学表达式 AST。
pub enum CalcExpr {
    /// 标量数字字面量。
    Number(f64),
    /// CSS Values 4 数学常量关键字（`infinity`/`-infinity`/`NaN`/`pi`/`e`）。
    Const(CalcConst),
    /// 百分比。
    Percentage(f64),
    /// 带单位量。
    Dimension {
        /// 数值。
        value: f64,
        /// 单位。
        unit: Unit,
    },
    /// `calc-size()` 第二参数中的 `size` 关键字（代表基值解析后的尺寸，量纲为 `<length>`）。
    SizeKeyword,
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
    /// 其它 CSS Values 4 数学函数（`round`/`mod`/`rem`/`sin`/`cos`/`tan`/`asin`/`acos`/`atan`/`atan2`/`pow`/`sqrt`/`hypot`/`log`/`exp`/`abs`/`sign`）。
    MathFn {
        /// 规范小写函数名。
        name: String,
        /// 已按函数签名校验的参数列表。
        args: Vec<CalcMathArg>,
    },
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

pub(crate) fn parse_value_tokens_depth(
    tokens: &[SpannedToken],
    depth: usize,
) -> Result<CssValue, ParseError> {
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

pub(crate) fn trim_ws(tokens: &[SpannedToken]) -> &[SpannedToken] {
    crate::lexer::trim_ws_tokens(tokens)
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
            if depth + 1 > MAX_VALUE_DEPTH {
                return Err(ParseError::new(
                    "CSS value nesting exceeds maximum depth",
                    tok.span.offset,
                ));
            }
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
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "initial" => CssValue::Wide(CssWideKeyword::Initial),
        "inherit" => CssValue::Wide(CssWideKeyword::Inherit),
        "unset" => CssValue::Wide(CssWideKeyword::Unset),
        "revert" => CssValue::Wide(CssWideKeyword::Revert),
        "revert-layer" => CssValue::Wide(CssWideKeyword::RevertLayer),
        "currentcolor" => {
            let raw = (name != "currentcolor").then(|| Box::from(name));
            CssValue::Color(CssColor::CurrentColor(raw))
        }
        "-webkit-link" => {
            let raw = (name != "-webkit-link").then(|| Box::from(name));
            CssValue::Color(CssColor::WebkitLink { active: false, raw })
        }
        "-webkit-activelink" => {
            let raw = (name != "-webkit-activelink").then(|| Box::from(name));
            CssValue::Color(CssColor::WebkitLink { active: true, raw })
        }
        _ => {
            if let Some(color) = SystemColor::from_css(&lower) {
                let raw = (name != color.canonical_lower()).then(|| Box::from(name));
                CssValue::Color(CssColor::System { color, raw })
            } else if let Some((canonical, rgba)) = lookup_named_color(&lower) {
                let raw = (name != canonical).then(|| Box::from(name));
                CssValue::Color(CssColor::Named {
                    name: canonical,
                    rgba,
                    raw,
                })
            } else {
                CssValue::Ident(name.to_owned())
            }
        }
    }
}

pub(crate) fn take_paren_slice<'a>(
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
    lower: &str,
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
    if let Some(math_res) =
        crate::value_calc::parse_math_function_depth(lower, inner, offset, depth)
    {
        return math_res.map(CssValue::Calc);
    }
    match lower {
        "url" => parse_url_function(inner, offset),
        "var" => parse_var_depth(inner, offset, depth),
        "attr" => parse_attr_depth(inner, offset, depth),
        "rgb" | "rgba" => crate::value_color::parse_rgb_or_var(lower, inner, offset, depth),
        "hsl" | "hsla" => crate::value_color::parse_hsl_or_var(lower, inner, offset, depth),
        "oklch" => crate::value_color::parse_oklch_or_var(inner, offset, depth),
        "hwb" | "lab" | "lch" | "oklab" | "color" => {
            crate::value_color::parse_other_color_fn(lower, inner, offset, depth)
        }
        "color-mix" => crate::value_color::parse_color_mix_or_var(inner, offset, depth),
        "calc-size" => {
            if tokens_contain_var_or_attr(inner) {
                parse_generic_function_args(lower, inner, offset, depth)
            } else {
                crate::value_calc::parse_calc_size_depth(inner, offset, depth)
            }
        }
        _ => parse_generic_function_args(lower, inner, offset, depth),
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
    for part in &parts {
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

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
