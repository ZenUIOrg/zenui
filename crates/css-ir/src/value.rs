//! 符号保留的 CSS 值语法 AST、单位、颜色空间与命名色查找表。

pub use crate::value_color_nfa::{
    ColorChannelSlot, check_color_legacy_comma_nfa, check_color_mix_nfa, check_color_space_nfa,
};
pub use crate::value_color_rel_ast::{check_relative_color_math_fn, is_css_math_fn_name};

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
