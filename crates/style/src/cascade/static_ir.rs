//! 编译期类型化静态级联 IR（`ZCT1`）数据结构定义。
//!
//! 取代默认静态目标中的 `ZCS1`/`ZCI1` 字节反序列化路径：
//! - `zenui-macro`（`view!`/`recipe!`/`css!`/`style="..."`）与 `crates/render/build.rs`
//!   在宿主编译期直接发射平坦后序数组构成的 `const StaticSheet` / `StaticInlineDecls`；
//! - 封闭枚举在 Rust 类型系统层面排除了 `@layer`、`@supports`、`@container style(...)`、
//!   CSS Nesting `&` 与全部 `FULL_CASCADE` 专属选择器/媒体特征；
//! - 与内部水合管线配合实现零 `zenui-css-value-parse`、零调用栈递归、
//!   两阶段三池原子水合。

use std::hash::{Hash, Hasher};

pub use super::property::StandardProperty;
pub use super::value::{CascadeSystemColor, CascadeWideKeyword, CompactUnit};

/// 静态 IR 中表示可选下标缺失的哨兵值。
pub const NONE_U32: u32 = u32::MAX;

/// ZenUI `CURRENT` 档位允许的 9 种封闭元素标签（类型系统层面阻断非 ZenUI HTML 标签）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticZenuiTag {
    /// `view`
    View,
    /// `text`
    Text,
    /// `button`
    Button,
    /// `checkbox`
    Checkbox,
    /// `text-input`
    TextInput,
    /// `icon`
    Icon,
    /// `image`
    Image,
    /// `overlay`
    Overlay,
    /// `form`
    Form,
}

impl StaticZenuiTag {
    /// 返回规范小写标签名。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Text => "text",
            Self::Button => "button",
            Self::Checkbox => "checkbox",
            Self::TextInput => "text-input",
            Self::Icon => "icon",
            Self::Image => "image",
            Self::Overlay => "overlay",
            Self::Form => "form",
        }
    }

    /// 从规范标签名（ASCII 大小写不敏感）构造封闭标签变体。
    #[must_use]
    pub fn from_css(tag: &str) -> Option<Self> {
        if tag.eq_ignore_ascii_case("view") {
            Some(Self::View)
        } else if tag.eq_ignore_ascii_case("text") {
            Some(Self::Text)
        } else if tag.eq_ignore_ascii_case("button") {
            Some(Self::Button)
        } else if tag.eq_ignore_ascii_case("checkbox") {
            Some(Self::Checkbox)
        } else if tag.eq_ignore_ascii_case("text-input") {
            Some(Self::TextInput)
        } else if tag.eq_ignore_ascii_case("icon") {
            Some(Self::Icon)
        } else if tag.eq_ignore_ascii_case("image") {
            Some(Self::Image)
        } else if tag.eq_ignore_ascii_case("overlay") {
            Some(Self::Overlay)
        } else if tag.eq_ignore_ascii_case("form") {
            Some(Self::Form)
        } else {
            None
        }
    }
}

/// 静态元素类型选择器（仅 `*` 或 9 种 ZenUI 封闭标签）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticElement {
    /// `*`
    Universal,
    /// 受支持 ZenUI 标签。
    Tag(StaticZenuiTag),
}

/// 静态伪元素（仅 `CURRENT` 支持的 4 种）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticPseudoElement {
    /// `::before`
    Before,
    /// `::after`
    After,
    /// `::placeholder`
    Placeholder,
    /// `::selection`
    Selection,
}

impl StaticPseudoElement {
    pub(super) const fn to_css(self) -> zenui_css_ir::selector::PseudoElement {
        match self {
            Self::Before => zenui_css_ir::selector::PseudoElement::Before,
            Self::After => zenui_css_ir::selector::PseudoElement::After,
            Self::Placeholder => zenui_css_ir::selector::PseudoElement::Placeholder,
            Self::Selection => zenui_css_ir::selector::PseudoElement::Selection,
        }
    }
}

/// 静态属性匹配运算符（排除 `CURRENT` 禁止的 `|=`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticAttrMatcher {
    /// `[attr]`
    Exists,
    /// `=`（`strings[idx]`）
    Exact(u32),
    /// `~=`（`strings[idx]`）
    Includes(u32),
    /// `^=`（`strings[idx]`）
    Prefix(u32),
    /// `$=`（`strings[idx]`）
    Suffix(u32),
    /// `*=`（`strings[idx]`）
    Substring(u32),
}

/// 静态属性大小写敏感标志。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticAttrCase {
    /// 默认
    Default,
    /// `i`
    Insensitive,
    /// `s`
    Sensitive,
}

impl StaticAttrCase {
    pub(super) const fn to_css(self) -> zenui_css_ir::selector::AttrCaseSensitivity {
        match self {
            Self::Default => zenui_css_ir::selector::AttrCaseSensitivity::Default,
            Self::Insensitive => zenui_css_ir::selector::AttrCaseSensitivity::Insensitive,
            Self::Sensitive => zenui_css_ir::selector::AttrCaseSensitivity::Sensitive,
        }
    }
}

/// 静态选择器组合符。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticCombinator {
    /// 后代组合符（空白）
    Descendant,
    /// `>`
    Child,
    /// `+`
    NextSibling,
    /// `~`
    SubsequentSibling,
}

impl StaticCombinator {
    pub(super) const fn to_css(self) -> zenui_css_ir::selector::Combinator {
        match self {
            Self::Descendant => zenui_css_ir::selector::Combinator::Descendant,
            Self::Child => zenui_css_ir::selector::Combinator::Child,
            Self::NextSibling => zenui_css_ir::selector::Combinator::NextSibling,
            Self::SubsequentSibling => zenui_css_ir::selector::Combinator::SubsequentSibling,
        }
    }

    pub(super) const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Descendant),
            1 => Some(Self::Child),
            2 => Some(Self::NextSibling),
            3 => Some(Self::SubsequentSibling),
            _ => None,
        }
    }
}

/// 静态无参数伪类（严格对齐 `CURRENT` 白名单）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticSimplePseudo {
    /// `:hover`
    Hover,
    /// `:focus`
    Focus,
    /// `:focus-visible`
    FocusVisible,
    /// `:focus-within`
    FocusWithin,
    /// `:active`
    Active,
    /// `:disabled`
    Disabled,
    /// `:enabled`
    Enabled,
    /// `:checked`
    Checked,
    /// `:indeterminate`
    Indeterminate,
    /// `:placeholder-shown`
    PlaceholderShown,
    /// `:optional`
    Optional,
    /// `:required`
    Required,
    /// `:valid`
    Valid,
    /// `:invalid`
    Invalid,
    /// `:in-range`
    InRange,
    /// `:out-of-range`
    OutOfRange,
    /// `:read-only`
    ReadOnly,
    /// `:read-write`
    ReadWrite,
    /// `:empty`
    Empty,
    /// `:open`
    Open,
    /// `:scope`
    Scope,
    /// `:root`
    Root,
    /// `:first-child`
    FirstChild,
    /// `:last-child`
    LastChild,
    /// `:only-child`
    OnlyChild,
    /// `:first-of-type`
    FirstOfType,
    /// `:last-of-type`
    LastOfType,
    /// `:only-of-type`
    OnlyOfType,
    /// `:dir(ltr)`
    DirLtr,
    /// `:dir(rtl)`
    DirRtl,
}

impl StaticSimplePseudo {
    pub(super) const fn to_css(self) -> zenui_css_ir::selector::PseudoClass {
        use zenui_css_ir::selector::{PseudoClass, TextDirection};
        match self {
            Self::Hover => PseudoClass::Hover,
            Self::Focus => PseudoClass::Focus,
            Self::FocusVisible => PseudoClass::FocusVisible,
            Self::FocusWithin => PseudoClass::FocusWithin,
            Self::Active => PseudoClass::Active,
            Self::Disabled => PseudoClass::Disabled,
            Self::Enabled => PseudoClass::Enabled,
            Self::Checked => PseudoClass::Checked,
            Self::Indeterminate => PseudoClass::Indeterminate,
            Self::PlaceholderShown => PseudoClass::PlaceholderShown,
            Self::Optional => PseudoClass::Optional,
            Self::Required => PseudoClass::Required,
            Self::Valid => PseudoClass::Valid,
            Self::Invalid => PseudoClass::Invalid,
            Self::InRange => PseudoClass::InRange,
            Self::OutOfRange => PseudoClass::OutOfRange,
            Self::ReadOnly => PseudoClass::ReadOnly,
            Self::ReadWrite => PseudoClass::ReadWrite,
            Self::Empty => PseudoClass::Empty,
            Self::Open => PseudoClass::Open,
            Self::Scope => PseudoClass::Scope,
            Self::Root => PseudoClass::Root,
            Self::FirstChild => PseudoClass::FirstChild,
            Self::LastChild => PseudoClass::LastChild,
            Self::OnlyChild => PseudoClass::OnlyChild,
            Self::FirstOfType => PseudoClass::FirstOfType,
            Self::LastOfType => PseudoClass::LastOfType,
            Self::OnlyOfType => PseudoClass::OnlyOfType,
            Self::DirLtr => PseudoClass::Dir(TextDirection::Ltr),
            Self::DirRtl => PseudoClass::Dir(TextDirection::Rtl),
        }
    }
}

/// 统一后序选择器节点（所有子节点下标必须严格小于自身下标，天然无环、零递归）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticSelNode {
    /// `.class`（`strings[idx]`）
    Class(u32),
    /// `#id`（`strings[idx]`）
    Id(u32),
    /// 属性选择器 `[name op val case]`
    Attr {
        /// 属性名在 `strings` 中的下标。
        name: u32,
        /// 匹配器。
        matcher: StaticAttrMatcher,
        /// 大小写敏感度。
        case: StaticAttrCase,
    },
    /// 无参数简单伪类。
    Pseudo(StaticSimplePseudo),
    /// `:nth-child(a*n + b)`
    NthChild(i32, i32),
    /// `:nth-last-child(a*n + b)`
    NthLastChild(i32, i32),
    /// `:nth-of-type(a*n + b)`
    NthOfType(i32, i32),
    /// `:nth-last-of-type(a*n + b)`
    NthLastOfType(i32, i32),
    /// `:not(complex...)`（`u32s[start..start+len]` 存 `Complex` 节点下标）
    Not(u32, u32),
    /// `:is(complex...)`
    Is(u32, u32),
    /// `:where(complex...)`
    Where(u32, u32),
    /// `:has(rel...)`（`u32s[start..start+len]` 存 `RelSel` 节点下标）
    Has(u32, u32),
    /// 复合选择器（`simples`: `u32s[start..start+len]` 存简单选择器节点下标）。
    Compound {
        /// 可选元素选择器。
        element: Option<StaticElement>,
        /// 简单选择器列表起始偏移（`u32s`）。
        simples_start: u32,
        /// 简单选择器数量。
        simples_len: u32,
        /// 可选尾随伪元素。
        pseudo_element: Option<StaticPseudoElement>,
    },
    /// 复杂选择器（`head` 为 `Compound` 下标，`u32s[tail_start..tail_start + tail_len * 2]` 存 `(comb_u32, compound_idx)`）。
    Complex {
        /// 头部复合选择器下标。
        head: u32,
        /// 尾部段起始偏移（`u32s`，每段 2 个 `u32`）。
        tail_start: u32,
        /// 尾部段数。
        tail_len: u32,
    },
    /// `:has(...)` 相对选择器。
    RelSel {
        /// 可选前导组合符（`CURRENT` 仅允许 `None` / `Descendant` / `Child` / `NextSibling`）。
        leading: Option<StaticCombinator>,
        /// 目标复杂选择器下标。
        selector: u32,
    },
    /// 顶层选择器列表（`u32s[start..start+len]` 存 `Complex` 节点下标）。
    List(u32, u32),
}

/// 静态 CSS 单位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticUnit {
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
    /// 其它自定义小写单位（`strings[idx]`）。
    Other(u32),
}

/// 静态 `calc()` 数学常量。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticCalcConst {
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

impl StaticCalcConst {
    pub(super) const fn to_css(self) -> zenui_css_ir::value::CalcConst {
        use zenui_css_ir::value::CalcConst;
        match self {
            Self::Infinity => CalcConst::Infinity,
            Self::NegInfinity => CalcConst::NegInfinity,
            Self::NaN => CalcConst::NaN,
            Self::Pi => CalcConst::Pi,
            Self::E => CalcConst::E,
        }
    }
}

/// 静态颜色空间。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticColorSpace {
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

impl StaticColorSpace {
    pub(super) const fn to_css(self) -> zenui_css_ir::value::ColorSpace {
        use zenui_css_ir::value::ColorSpace;
        match self {
            Self::Srgb => ColorSpace::Srgb,
            Self::SrgbLinear => ColorSpace::SrgbLinear,
            Self::DisplayP3 => ColorSpace::DisplayP3,
            Self::A98Rgb => ColorSpace::A98Rgb,
            Self::ProphotoRgb => ColorSpace::ProphotoRgb,
            Self::Rec2020 => ColorSpace::Rec2020,
            Self::Xyz => ColorSpace::Xyz,
            Self::XyzD50 => ColorSpace::XyzD50,
            Self::XyzD65 => ColorSpace::XyzD65,
            Self::Oklab => ColorSpace::Oklab,
            Self::Oklch => ColorSpace::Oklch,
            Self::Lab => ColorSpace::Lab,
            Self::Lch => ColorSpace::Lch,
            Self::Hsl => ColorSpace::Hsl,
            Self::Hwb => ColorSpace::Hwb,
        }
    }
}

/// 静态极坐标色相插值方法。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticHueMethod {
    /// `shorter hue`
    Shorter,
    /// `longer hue`
    Longer,
    /// `increasing hue`
    Increasing,
    /// `decreasing hue`
    Decreasing,
}

impl StaticHueMethod {
    pub(super) const fn to_css(self) -> zenui_css_ir::value::HueInterpolationMethod {
        use zenui_css_ir::value::HueInterpolationMethod;
        match self {
            Self::Shorter => HueInterpolationMethod::Shorter,
            Self::Longer => HueInterpolationMethod::Longer,
            Self::Increasing => HueInterpolationMethod::Increasing,
            Self::Decreasing => HueInterpolationMethod::Decreasing,
        }
    }
}

/// 后序平坦 `CalcExpr` 节点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticCalc {
    /// `f64s[idx]`
    Num(u32),
    /// 数学常量。
    Const(StaticCalcConst),
    /// `f64s[idx]%`
    Pct(u32),
    /// `f64s[val_idx]` + `unit`
    Dim(u32, StaticUnit),
    /// `calc-size()` 的 `size` 关键字。
    SizeKeyword,
    /// `var(strings[name], opt val_nodes[fb], opt strings[fb_raw])`
    Var(u32, u32, u32),
    /// `-x`
    Neg(u32),
    /// `a + b`
    Add(u32, u32),
    /// `a - b`
    Sub(u32, u32),
    /// `a * b`
    Mul(u32, u32),
    /// `a / b`
    Div(u32, u32),
    /// `min(u32s[start..start+len])`
    Min(u32, u32),
    /// `max(u32s[start..start+len])`
    Max(u32, u32),
    /// `clamp(a, b, c)`
    Clamp(u32, u32, u32),
    /// 其它数学函数：`strings[name]`，`u32s[start..start+len*2]` 存 `(kind: 0=Expr|1=Keyword, idx)`。
    MathFn(u32, u32, u32),
}

/// 后序平坦 `CssValue` 节点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticVal {
    /// 空值。
    Empty,
    /// CSS-wide 关键字。
    Wide(CascadeWideKeyword),
    /// 标识符 `strings[idx]`。
    Ident(u32),
    /// 引号字符串 `strings[idx]`。
    Str(u32),
    /// `f64s[idx]`。
    Num(u32),
    /// `f64s[idx]%`。
    Pct(u32),
    /// `f64s[val_idx]` + `unit`。
    Dim(u32, StaticUnit),
    /// 十六进制 RGBA 颜色。
    ColorHex([u8; 4]),
    /// 标准命名色下标 + 可选原始拼写 `strings[raw]`（`NONE_U32` 为 `None`）。
    ColorNamed(u8, u32),
    /// `currentColor` + 可选原始拼写 `strings[raw]`。
    ColorCurrent(u32),
    /// 系统色 + 可选原始拼写 `strings[raw]`。
    ColorSystem(CascadeSystemColor, u32),
    /// `rgb(...)`：`u32s[start..start+4]` 存 `[r, g, b, opt_alpha]`。
    ColorRgb(u32),
    /// `hsl(...)`：`u32s[start..start+4]` 存 `[h, s, l, opt_alpha]`。
    ColorHsl(u32, bool),
    /// `oklch(...)`：`u32s[start..start+4]` 存 `[l, c, h, opt_alpha]`。
    ColorOklch(u32),
    /// `color-mix(in space [hue], ...)`：`u32s[start..start+4]` 存 `[left_c, opt_left_p, right_c, opt_right_p]`。
    ColorMix(StaticColorSpace, Option<StaticHueMethod>, u32),
    /// `var(strings[name], opt val_nodes[fb], opt strings[fb_raw])`。
    Var(u32, u32, u32),
    /// `calc_nodes[idx]`。
    Calc(u32),
    /// `f64s[num] / f64s[den]`。
    Ratio(u32, u32),
    /// `strings[name](u32s[start..start+len])`。
    Func(u32, u32, u32),
    /// 空白分隔列表 `u32s[start..start+len]`。
    SpaceList(u32, u32),
    /// 逗号分隔列表 `u32s[start..start+len]`。
    CommaList(u32, u32),
    /// 单标点字符。
    Delim(char),
    /// `#hash`（`strings[idx]`）。
    Hash(u32),
    /// `(...)` 分组块。
    Paren(u32),
    /// `[...]` 分组块。
    Bracket(u32),
    /// 原始自定义属性记号流（仅允许用于自定义属性，标准属性水合期拒绝）。
    RawTokens(u32),
}

/// 静态驻留值池条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticPoolEntry {
    /// 标准属性值条目（`val_nodes[val]` + 可选 `strings[raw]`）。
    Css {
        /// `val_nodes` 下标。
        val: u32,
        /// 可选规范原始文本在 `strings` 中的下标（`NONE_U32` 为 `None`）。
        raw: u32,
    },
    /// 自定义属性值条目（`val_nodes[val]` + 规范原文 + 作者原文）。
    Custom {
        /// `val_nodes` 下标。
        val: u32,
        /// 规范原文在 `strings` 中的下标。
        raw: u32,
        /// 作者原文在 `strings` 中的下标。
        author: u32,
    },
}

/// 静态属性标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticPropId {
    /// 标准属性（水合期复核 `CURRENT` 支持位）。
    Std(StandardProperty),
    /// 自定义属性（`custom_props[idx]`）。
    Custom(u32),
}

/// 静态声明值（内联标量零池化，复杂值引用 `pool_entries[idx]`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticDeclVal {
    /// 空值。
    Empty,
    /// CSS-wide 关键字。
    Wide(CascadeWideKeyword),
    /// `f32::to_bits` 有限数。
    Num(u32),
    /// `f32::to_bits` 有限百分比。
    Pct(u32),
    /// `f32::to_bits` + 标准紧凑单位。
    Dim(u32, CompactUnit),
    /// 内联 RGBA8 颜色。
    Srgba([u8; 4]),
    /// 标准命名色下标。
    NamedColor(u8),
    /// `currentColor`。
    CurrentColor,
    /// 系统色。
    SysColor(CascadeSystemColor),
    /// 比例 `(num_f32_bits, den_f32_bits)`。
    Ratio(u32, u32),
    /// 池化标识符（`pool_entries[idx]`）。
    Ident(u32),
    /// 池化 `var()`（`pool_entries[idx]`）。
    Var(u32),
    /// 池化 `calc()`（`pool_entries[idx]`）。
    Calc(u32),
    /// 池化复合值（`pool_entries[idx]`）。
    Complex(u32),
    /// 池化自定义属性值（`pool_entries[idx]`）。
    CustomRaw(u32),
}

/// 静态单条 CSS 声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticDecl {
    /// 属性名。
    pub prop: StaticPropId,
    /// 声明值。
    pub val: StaticDeclVal,
    /// 是否 `!important`。
    pub important: bool,
}

/// 静态范围比较运算符。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticRangeOp {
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

impl StaticRangeOp {
    pub(super) const fn to_css(self) -> zenui_css_ir::at_rule::RangeOp {
        use zenui_css_ir::at_rule::RangeOp;
        match self {
            Self::Lt => RangeOp::Lt,
            Self::Le => RangeOp::Le,
            Self::Gt => RangeOp::Gt,
            Self::Ge => RangeOp::Ge,
            Self::Eq => RangeOp::Eq,
        }
    }
}

/// 静态媒体类型（仅 `CURRENT` 支持的 `all` / `screen`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticMediaType {
    /// `all`
    All,
    /// `screen`
    Screen,
}

impl StaticMediaType {
    pub(super) const fn to_css(self) -> zenui_css_ir::at_rule::MediaType {
        match self {
            Self::All => zenui_css_ir::at_rule::MediaType::All,
            Self::Screen => zenui_css_ir::at_rule::MediaType::Screen,
        }
    }
}

/// 统一后序 `@media` 节点（严格对齐 `CURRENT` 白名单）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticMediaNode {
    /// `width <op> val_nodes[val]`
    Width(StaticRangeOp, u32),
    /// `height <op> val_nodes[val]`
    Height(StaticRangeOp, u32),
    /// `orientation: strings[idx]`
    Orientation(u32),
    /// `prefers-color-scheme: strings[idx]`
    PrefersColorScheme(u32),
    /// `prefers-reduced-motion: strings[idx]`
    PrefersReducedMotion(u32),
    /// `prefers-contrast: strings[idx]`
    PrefersContrast(u32),
    /// `forced-colors: strings[idx]`
    ForcedColors(u32),
    /// `pointer: strings[idx]`
    Pointer(u32),
    /// `any-pointer: strings[idx]`
    AnyPointer(u32),
    /// `hover: strings[idx]`
    Hover(u32),
    /// `any-hover: strings[idx]`
    AnyHover(u32),
    /// `not <cond>`
    Not(u32),
    /// `and(u32s[start..start+len])`
    And(u32, u32),
    /// `or(u32s[start..start+len])`
    Or(u32, u32),
    /// 单条 `@media` 查询。
    Query {
        /// 是否顶层取反。
        negated: bool,
        /// 可选媒体类型。
        media_type: Option<StaticMediaType>,
        /// 可选条件树下标（`NONE_U32` 为 `None`）。
        condition: u32,
    },
    /// `@media` 查询列表（`u32s[start..start+len]` 存 `Query` 下标）。
    List(u32, u32),
}

/// 统一后序 `@container` 节点（仅 `CURRENT` 支持的尺寸查询，排除 `style(...)` 与其它 `FULL_CASCADE` 特征）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticContainerNode {
    /// `inline-size / width <op> val_nodes[val]`
    InlineSize(StaticRangeOp, u32),
    /// `block-size / height <op> val_nodes[val]`
    BlockSize(StaticRangeOp, u32),
    /// `not <cond>`
    Not(u32),
    /// `and(u32s[start..start+len])`
    And(u32, u32),
    /// `or(u32s[start..start+len])`
    Or(u32, u32),
    /// 单条 `@container` 尺寸查询。
    Query {
        /// 可选具名容器名在 `strings` 中的下标（`NONE_U32` 为 `None`）。
        name: u32,
        /// 是否顶层取反。
        negated: bool,
        /// 必需的尺寸条件树下标。
        condition: u32,
    },
}

/// 静态规则条件（无 `@supports` 变体）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticCond {
    /// `@media`（`media_nodes[idx]` 须为 `List`）
    Media(u32),
    /// `@container`（`container_nodes[idx]` 须为 `Query`）
    Container(u32),
    /// `@starting-style`
    StartingStyle,
}

/// 后序 `@property` 语法描述符节点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StaticSyntaxNode {
    /// `*`
    Universal,
    /// `<length>`
    Length,
    /// `<percentage>`
    Percentage,
    /// `<length-percentage>`
    LengthPercentage,
    /// `<color>`
    Color,
    /// `<number>`
    Number,
    /// `<integer>`
    Integer,
    /// `<angle>`
    Angle,
    /// `<time>`
    Time,
    /// `<resolution>`
    Resolution,
    /// `<custom-ident>`
    CustomIdent,
    /// `<string>`
    StringVal,
    /// `<url>`
    Url,
    /// `<image>`
    Image,
    /// `<transform-function>`
    TransformFunction,
    /// `<transform-list>`
    TransformList,
    /// 精确关键字 `strings[idx]`。
    Ident(u32),
    /// `|` 联合语法（`u32s[start..start+len]` 存子语法下标）。
    Union(u32, u32),
    /// `+` 或 `#` 乘法器（`(child_idx, is_comma)`）。
    Multiplier(u32, bool),
}

/// 静态样式规则（无 `@layer` 字段，规则数组本身已按确定性级联顺序稠密排列）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticRule {
    /// 选择器列表在 `sel_nodes` 中的下标（须为 `StaticSelNode::List`）。
    pub sel_list: u32,
    /// 条件切片起始偏移（`conditions`）。
    pub cond_start: u32,
    /// 条件数量。
    pub cond_len: u32,
    /// 声明切片起始偏移（`decls`）。
    pub decl_start: u32,
    /// 声明数量。
    pub decl_len: u32,
    /// 可选类名标签在 `strings` 中的下标（`NONE_U32` 为 `None`）。
    pub label: u32,
    /// 是否直接命中主体节点。
    pub match_subject_directly: bool,
}

/// 静态 `@property` 规则（无 `@layer` 字段，携带编译期预解析的初始值 `val_nodes` 下标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticPropRule {
    /// 自定义属性在 `custom_props` 中的下标。
    pub custom_idx: u32,
    /// 语法描述符在 `syntax_nodes` 中的下标。
    pub syntax: u32,
    /// 是否可继承。
    pub inherits: bool,
    /// 可选初始值文本在 `strings` 中的下标（`NONE_U32` 为 `None`）。
    pub initial_raw: u32,
    /// 可选预解析初始值在 `val_nodes` 中的下标（`NONE_U32` 为 `None`）。
    pub initial_val: u32,
    /// 条件切片起始偏移（`conditions`）。
    pub cond_start: u32,
    /// 条件数量。
    pub cond_len: u32,
}

/// 静态 `@keyframes` 停点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticKfStop {
    /// 停点万分比偏移在 `u32s` 中的起始下标。
    pub off_start: u32,
    /// 停点偏移数量。
    pub off_len: u32,
    /// 声明在 `decls` 中的起始下标。
    pub decl_start: u32,
    /// 声明数量。
    pub decl_len: u32,
}

/// 静态 `@keyframes` 定义（无 `@layer` 字段）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticKeyframe {
    /// 动画名在 `strings` 中的下标。
    pub name: u32,
    /// 停点在 `kf_stops` 中的起始下标。
    pub stop_start: u32,
    /// 停点数量。
    pub stop_len: u32,
    /// 条件切片起始偏移（`conditions`）。
    pub cond_start: u32,
    /// 条件数量。
    pub cond_len: u32,
}

/// 静态 `@theme default` 条目（携带编译期预解析 `val_nodes` 下标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticThemeDefault {
    /// 自定义属性在 `custom_props` 中的下标。
    pub custom_idx: u32,
    /// 原始值文本在 `strings` 中的下标。
    pub raw: u32,
    /// 可选预解析值在 `val_nodes` 中的下标（`NONE_U32` 为 `None`）。
    pub val: u32,
}

/// 静态已编译样式表（`const` 构造、零解析水合、类型系统封闭不可伪造）。
#[derive(Clone, Copy, Debug)]
pub struct StaticSheet {
    /// 本表所需可选渲染能力位掩码（水合期按类型化 AST 复算核验）。
    pub required_caps: u32,
    /// 去重字符串池。
    pub strings: &'static [&'static str],
    /// 去重 `f64` 常量池。
    pub f64s: &'static [f64],
    /// 共享 `u32` 索引/偏移池。
    pub u32s: &'static [u32],
    /// 后序 `CalcExpr` 节点表。
    pub calc_nodes: &'static [StaticCalc],
    /// 后序 `CssValue` 节点表。
    pub val_nodes: &'static [StaticVal],
    /// 静态值驻留池条目。
    pub pool_entries: &'static [StaticPoolEntry],
    /// 自定义属性名在 `strings` 中的下标表。
    pub custom_props: &'static [u32],
    /// 全部规则与关键帧声明平坦表。
    pub decls: &'static [StaticDecl],
    /// 后序选择器节点表。
    pub sel_nodes: &'static [StaticSelNode],
    /// 后序 `@media` 节点表。
    pub media_nodes: &'static [StaticMediaNode],
    /// 后序 `@container` 节点表。
    pub container_nodes: &'static [StaticContainerNode],
    /// 条件规则表。
    pub conditions: &'static [StaticCond],
    /// 后序 `@property` 语法节点表。
    pub syntax_nodes: &'static [StaticSyntaxNode],
    /// 样式规则表。
    pub rules: &'static [StaticRule],
    /// `@property` 规则表。
    pub properties: &'static [StaticPropRule],
    /// `@keyframes` 停点平坦表。
    pub kf_stops: &'static [StaticKfStop],
    /// `@keyframes` 定义表。
    pub keyframes: &'static [StaticKeyframe],
    /// 样式表声明的 class hook（`strings` 下标）。
    pub hooks: &'static [u32],
    /// Tailwind `@theme default` 主题默认表。
    pub theme_defaults: &'static [StaticThemeDefault],
}

impl StaticSheet {
    /// 空静态样式表常量（供宏展开 `..StaticSheet::EMPTY` 省略空表字段）。
    pub const EMPTY: Self = Self {
        required_caps: 0,
        strings: &[],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[],
        decls: &[],
        sel_nodes: &[],
        media_nodes: &[],
        container_nodes: &[],
        conditions: &[],
        syntax_nodes: &[],
        rules: &[],
        properties: &[],
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
}

fn eq_f64_bits(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn hash_f64_bits<H: Hasher>(slice: &[f64], state: &mut H) {
    slice.len().hash(state);
    for &v in slice {
        v.to_bits().hash(state);
    }
}

impl PartialEq for StaticSheet {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        self.required_caps == other.required_caps
            && self.strings == other.strings
            && eq_f64_bits(self.f64s, other.f64s)
            && self.u32s == other.u32s
            && self.calc_nodes == other.calc_nodes
            && self.val_nodes == other.val_nodes
            && self.pool_entries == other.pool_entries
            && self.custom_props == other.custom_props
            && self.decls == other.decls
            && self.sel_nodes == other.sel_nodes
            && self.media_nodes == other.media_nodes
            && self.container_nodes == other.container_nodes
            && self.conditions == other.conditions
            && self.syntax_nodes == other.syntax_nodes
            && self.rules == other.rules
            && self.properties == other.properties
            && self.kf_stops == other.kf_stops
            && self.keyframes == other.keyframes
            && self.hooks == other.hooks
            && self.theme_defaults == other.theme_defaults
    }
}

impl Eq for StaticSheet {}

impl Hash for StaticSheet {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.required_caps.hash(state);
        self.strings.hash(state);
        hash_f64_bits(self.f64s, state);
        self.u32s.hash(state);
        self.calc_nodes.hash(state);
        self.val_nodes.hash(state);
        self.pool_entries.hash(state);
        self.custom_props.hash(state);
        self.decls.hash(state);
        self.sel_nodes.hash(state);
        self.media_nodes.hash(state);
        self.container_nodes.hash(state);
        self.conditions.hash(state);
        self.syntax_nodes.hash(state);
        self.rules.hash(state);
        self.properties.hash(state);
        self.kf_stops.hash(state);
        self.keyframes.hash(state);
        self.hooks.hash(state);
        self.theme_defaults.hash(state);
    }
}

/// 静态已编译内联声明序列（`style="..."` / 静态 `style:<prop>="literal"`）。
#[derive(Clone, Copy, Debug)]
pub struct StaticInlineDecls {
    /// 本批内联声明所需可选渲染能力位掩码（水合期复算核验）。
    pub required_caps: u32,
    /// 去重字符串池。
    pub strings: &'static [&'static str],
    /// 去重 `f64` 常量池。
    pub f64s: &'static [f64],
    /// 共享 `u32` 索引池。
    pub u32s: &'static [u32],
    /// 后序 `CalcExpr` 节点表。
    pub calc_nodes: &'static [StaticCalc],
    /// 后序 `CssValue` 节点表。
    pub val_nodes: &'static [StaticVal],
    /// 静态值驻留池条目。
    pub pool_entries: &'static [StaticPoolEntry],
    /// 自定义属性名在 `strings` 中的下标表。
    pub custom_props: &'static [u32],
    /// 内联声明表。
    pub decls: &'static [StaticDecl],
}

impl StaticInlineDecls {
    /// 空静态内联声明常量。
    pub const EMPTY: Self = Self {
        required_caps: 0,
        strings: &[],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[],
        decls: &[],
    };
}

impl PartialEq for StaticInlineDecls {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        self.required_caps == other.required_caps
            && self.strings == other.strings
            && eq_f64_bits(self.f64s, other.f64s)
            && self.u32s == other.u32s
            && self.calc_nodes == other.calc_nodes
            && self.val_nodes == other.val_nodes
            && self.pool_entries == other.pool_entries
            && self.custom_props == other.custom_props
            && self.decls == other.decls
    }
}

impl Eq for StaticInlineDecls {}

impl Hash for StaticInlineDecls {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.required_caps.hash(state);
        self.strings.hash(state);
        hash_f64_bits(self.f64s, state);
        self.u32s.hash(state);
        self.calc_nodes.hash(state);
        self.val_nodes.hash(state);
        self.pool_entries.hash(state);
        self.custom_props.hash(state);
        self.decls.hash(state);
    }
}
