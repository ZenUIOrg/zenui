//! 紧凑 `Copy + Eq` 级联声明值与有界值驻留池。
//!
//! 级联和失效路径以值语义复制和比较 [`Decl`]，不在热路径持有堆分配的 AST。
//! 标量、长度、颜色与 CSS-wide 关键字直接内联存放在 [`Value`] 中（原始声明数值
//! 以规范化 [`F32Bits`] 压缩以保持 `Decl` 在 24 字节内；resolve 阶段产出计算样式
//! 时再按设计约定落成定点整数与 RGBA8）；符号表达式（`var()`、`calc()`、
//! `color-mix()`、`oklch()`、列表与函数）经有界池 [`ValuePoolId`] 驻留，既维持
//! `Decl: Copy + Eq + Hash`，也保持解析阶段不折叠符号值的不变量，供 resolve 阶段
//! 无损取回完整 [`CssValue`]。

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, OnceLock, PoisonError};

use zenui_css::parser::{ParsedDeclaration, parse_inline_style};
use zenui_css::value::{
    CalcExpr, ColorMixStop, CssColor, CssValue, CssWideKeyword, ListSeparator, SystemColor, Unit,
    canonicalize_raw_tokens, lookup_named_color_index, named_color_by_index,
};

use super::property::{
    CustomPropId, InternCapacityError, PropertyId, PropertyInternError, StandardProperty,
};

/// 复杂值驻留池的容量上限，防止动态样式输入造成无界内存增长。
pub const MAX_INTERNED_VALUES: usize = 131_072;

/// 驻留 [`Decl`] 或 [`Value`] 时的错误。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeclInternError {
    /// 属性名驻留表达到容量上限。
    PropertyCapacity(InternCapacityError),
    /// 未知标准 CSS 属性（不会写入自定义属性驻留表）。
    UnknownProperty(String),
    /// 复杂值驻留池达到容量上限。
    ValueCapacity,
    /// 数值包含非有限浮点数（`calc()` 数学常量外的 `NaN` / `±∞`）。
    NonFiniteNumber,
}

impl From<InternCapacityError> for DeclInternError {
    fn from(err: InternCapacityError) -> Self {
        Self::PropertyCapacity(err)
    }
}

impl From<PropertyInternError> for DeclInternError {
    fn from(err: PropertyInternError) -> Self {
        match err {
            PropertyInternError::Capacity(cap) => Self::PropertyCapacity(cap),
            PropertyInternError::UnknownProperty(name) => Self::UnknownProperty(name),
        }
    }
}

impl fmt::Display for DeclInternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PropertyCapacity(e) => write!(f, "{e}"),
            Self::UnknownProperty(name) => write!(f, "unknown CSS property `{name}`"),
            Self::ValueCapacity => write!(
                f,
                "cascade value pool reached its capacity limit ({MAX_INTERNED_VALUES})"
            ),
            Self::NonFiniteNumber => {
                write!(
                    f,
                    "CSS numeric value must be finite (except calc() math constants)"
                )
            }
        }
    }
}

impl std::error::Error for DeclInternError {}

/// 解析并驻留内联 CSS 声明时的错误（Tier 1 稳定错误类型，不暴露内部解析器类型）。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeclParseError {
    /// CSS 语法解析失败。
    Parse(String),
    /// 声明驻留或属性名校验失败。
    Intern(DeclInternError),
}

impl From<DeclInternError> for DeclParseError {
    fn from(err: DeclInternError) -> Self {
        Self::Intern(err)
    }
}

impl fmt::Display for DeclParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "{msg}"),
            Self::Intern(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DeclParseError {}

/// CSS-wide 关键字（Tier 1 级联契约值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CascadeWideKeyword {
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

impl CascadeWideKeyword {
    pub(crate) const fn from_css(kw: CssWideKeyword) -> Self {
        match kw {
            CssWideKeyword::Initial => Self::Initial,
            CssWideKeyword::Inherit => Self::Inherit,
            CssWideKeyword::Unset => Self::Unset,
            CssWideKeyword::Revert => Self::Revert,
            CssWideKeyword::RevertLayer => Self::RevertLayer,
        }
    }

    pub(crate) const fn to_css(self) -> CssWideKeyword {
        match self {
            Self::Initial => CssWideKeyword::Initial,
            Self::Inherit => CssWideKeyword::Inherit,
            Self::Unset => CssWideKeyword::Unset,
            Self::Revert => CssWideKeyword::Revert,
            Self::RevertLayer => CssWideKeyword::RevertLayer,
        }
    }
}

/// CSS Color 4 系统色（Tier 1 级联契约值，供 `forced-colors` 使用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CascadeSystemColor {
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

impl CascadeSystemColor {
    pub(crate) const fn from_css(sys: SystemColor) -> Self {
        match sys {
            SystemColor::Canvas => Self::Canvas,
            SystemColor::CanvasText => Self::CanvasText,
            SystemColor::LinkText => Self::LinkText,
            SystemColor::VisitedText => Self::VisitedText,
            SystemColor::ActiveText => Self::ActiveText,
            SystemColor::ButtonFace => Self::ButtonFace,
            SystemColor::ButtonText => Self::ButtonText,
            SystemColor::ButtonBorder => Self::ButtonBorder,
            SystemColor::Field => Self::Field,
            SystemColor::FieldText => Self::FieldText,
            SystemColor::Highlight => Self::Highlight,
            SystemColor::HighlightText => Self::HighlightText,
            SystemColor::SelectedItem => Self::SelectedItem,
            SystemColor::SelectedItemText => Self::SelectedItemText,
            SystemColor::Mark => Self::Mark,
            SystemColor::MarkText => Self::MarkText,
            SystemColor::GrayText => Self::GrayText,
            SystemColor::AccentColor => Self::AccentColor,
            SystemColor::AccentColorText => Self::AccentColorText,
        }
    }

    pub(crate) const fn to_css(self) -> SystemColor {
        match self {
            Self::Canvas => SystemColor::Canvas,
            Self::CanvasText => SystemColor::CanvasText,
            Self::LinkText => SystemColor::LinkText,
            Self::VisitedText => SystemColor::VisitedText,
            Self::ActiveText => SystemColor::ActiveText,
            Self::ButtonFace => SystemColor::ButtonFace,
            Self::ButtonText => SystemColor::ButtonText,
            Self::ButtonBorder => SystemColor::ButtonBorder,
            Self::Field => SystemColor::Field,
            Self::FieldText => SystemColor::FieldText,
            Self::Highlight => SystemColor::Highlight,
            Self::HighlightText => SystemColor::HighlightText,
            Self::SelectedItem => SystemColor::SelectedItem,
            Self::SelectedItemText => SystemColor::SelectedItemText,
            Self::Mark => SystemColor::Mark,
            Self::MarkText => SystemColor::MarkText,
            Self::GrayText => SystemColor::GrayText,
            Self::AccentColor => SystemColor::AccentColor,
            Self::AccentColorText => SystemColor::AccentColorText,
        }
    }
}

/// 规范化的 `f32` 位表示：`-0.0` 归并到 `+0.0`，禁止 `NaN`，支持 `Eq + Hash`。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct F32Bits(u32);

impl F32Bits {
    /// 仅当 `f64` 可无损且有限地表示为 `f32`（`f64::from(value as f32) == value`）时返回 `Some`。
    /// 无法无损缩窄的有限 `f64`（如 `0.123456789012345` 或超出 `f32` 量程的数值）交由
    /// 驻留池按完整 `f64` 保存，避免解析期发生静默精度截断或溢出。
    pub fn from_f64_exact(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        if value == 0.0 {
            return Some(Self(0.0_f32.to_bits()));
        }
        let v = value as f32;
        if v.is_finite() && f64::from(v) == value {
            Some(Self(v.to_bits()))
        } else {
            None
        }
    }

    /// 还原为 `f32`。
    pub const fn to_f32(self) -> f32 {
        f32::from_bits(self.0)
    }
}

impl fmt::Debug for F32Bits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_f32())
    }
}

/// 可内联存放的固定 CSS 单位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CompactUnit {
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
}

impl CompactUnit {
    fn from_css(unit: &Unit) -> Option<Self> {
        match unit {
            Unit::Px => Some(Self::Px),
            Unit::Pt => Some(Self::Pt),
            Unit::Rem => Some(Self::Rem),
            Unit::Em => Some(Self::Em),
            Unit::Fr => Some(Self::Fr),
            Unit::Deg => Some(Self::Deg),
            Unit::Rad => Some(Self::Rad),
            Unit::Turn => Some(Self::Turn),
            Unit::Grad => Some(Self::Grad),
            Unit::Ms => Some(Self::Ms),
            Unit::S => Some(Self::S),
            Unit::Vw => Some(Self::Vw),
            Unit::Vh => Some(Self::Vh),
            Unit::Dvw => Some(Self::Dvw),
            Unit::Dvh => Some(Self::Dvh),
            Unit::Svw => Some(Self::Svw),
            Unit::Svh => Some(Self::Svh),
            Unit::Lvw => Some(Self::Lvw),
            Unit::Lvh => Some(Self::Lvh),
            Unit::Ch => Some(Self::Ch),
            Unit::Ex => Some(Self::Ex),
            Unit::Cap => Some(Self::Cap),
            Unit::Ic => Some(Self::Ic),
            Unit::Lh => Some(Self::Lh),
            Unit::Rlh => Some(Self::Rlh),
            Unit::Cqw => Some(Self::Cqw),
            Unit::Cqh => Some(Self::Cqh),
            Unit::Cqi => Some(Self::Cqi),
            Unit::Cqb => Some(Self::Cqb),
            Unit::Cqmin => Some(Self::Cqmin),
            Unit::Cqmax => Some(Self::Cqmax),
            Unit::Other(_) => None,
        }
    }

    fn to_css(self) -> Unit {
        match self {
            Self::Px => Unit::Px,
            Self::Pt => Unit::Pt,
            Self::Rem => Unit::Rem,
            Self::Em => Unit::Em,
            Self::Fr => Unit::Fr,
            Self::Deg => Unit::Deg,
            Self::Rad => Unit::Rad,
            Self::Turn => Unit::Turn,
            Self::Grad => Unit::Grad,
            Self::Ms => Unit::Ms,
            Self::S => Unit::S,
            Self::Vw => Unit::Vw,
            Self::Vh => Unit::Vh,
            Self::Dvw => Unit::Dvw,
            Self::Dvh => Unit::Dvh,
            Self::Svw => Unit::Svw,
            Self::Svh => Unit::Svh,
            Self::Lvw => Unit::Lvw,
            Self::Lvh => Unit::Lvh,
            Self::Ch => Unit::Ch,
            Self::Ex => Unit::Ex,
            Self::Cap => Unit::Cap,
            Self::Ic => Unit::Ic,
            Self::Lh => Unit::Lh,
            Self::Rlh => Unit::Rlh,
            Self::Cqw => Unit::Cqw,
            Self::Cqh => Unit::Cqh,
            Self::Cqi => Unit::Cqi,
            Self::Cqb => Unit::Cqb,
            Self::Cqmin => Unit::Cqmin,
            Self::Cqmax => Unit::Cqmax,
        }
    }
}

/// 经验证的 CSS Color 4 标准命名色只读表句柄（私有内部下标，防止越界构造）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NamedColorId(u8);

impl NamedColorId {
    /// 按 ASCII 大小写无关的 CSS 命名色名称构造句柄；未知名称返回 `None`。
    pub fn from_name(name: &str) -> Option<Self> {
        lookup_named_color_index(name).map(Self)
    }

    /// 规范小写命名色字符串。
    pub fn as_str(self) -> &'static str {
        named_color_by_index(self.0)
            .map(|(name, _)| name)
            .unwrap_or("transparent")
    }

    /// 对应的 sRGB RGBA8 值。
    pub fn rgba(self) -> [u8; 4] {
        named_color_by_index(self.0)
            .map(|(_, rgba)| rgba)
            .unwrap_or([0, 0, 0, 0])
    }
}

impl fmt::Debug for NamedColorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NamedColorId({:?})", self.as_str())
    }
}

/// 可内联存放的颜色值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompactColor {
    /// 十六进制解码得到的 sRGB RGBA8。
    Srgba([u8; 4]),
    /// CSS Color 4 标准命名色（按规范小写名与 RGBA8 紧凑存储）。
    Named(NamedColorId),
    /// `currentColor`（在 resolve 阶段读取元素计算后的 `color`）。
    CurrentColor,
    /// CSS Color 4 系统色（供 `forced-colors` 使用）。
    System(CascadeSystemColor),
}

impl CompactColor {
    /// 若为直接可解码的 sRGB 颜色（十六进制或标准命名色），返回其 RGBA8。
    pub fn to_srgba(self) -> Option<[u8; 4]> {
        match self {
            Self::Srgba(rgba) => Some(rgba),
            Self::Named(id) => Some(id.rgba()),
            Self::CurrentColor | Self::System(_) => None,
        }
    }
}

/// 驻留池中的复杂 CSS 值句柄。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ValuePoolId(u32);

impl ValuePoolId {
    /// 内部编号。
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// 取回驻留的完整 [`CssValue`]（供 crate 内部 resolve 与诊断使用）。
    pub(crate) fn to_css_value(self) -> CssValue {
        let pool = value_pool();
        pool.values
            .get(self.0 as usize)
            .expect("ValuePoolId is always minted by the pool")
            .css_value()
            .clone()
    }

    /// 若本槽位保存了用于 `var()` 记号级代换的规范化原始文本，取回该文本。
    pub(crate) fn raw_var_text(self) -> Option<String> {
        let pool = value_pool();
        match pool
            .values
            .get(self.0 as usize)
            .expect("ValuePoolId is always minted by the pool")
        {
            PoolEntry::Css { raw, .. } => raw.clone(),
            PoolEntry::Custom { raw, .. } => Some(raw.clone()),
        }
    }

    /// 若本槽位保存了自定义属性，取回保留原始引号边界的作者原文（供 `CustomResolver` 遵循 CSS Custom Properties 1）。
    pub(crate) fn author_custom_text(self) -> Option<String> {
        let pool = value_pool();
        match pool
            .values
            .get(self.0 as usize)
            .expect("ValuePoolId is always minted by the pool")
        {
            PoolEntry::Css { .. } => None,
            PoolEntry::Custom { author_raw, .. } => Some(author_raw.clone()),
        }
    }

    /// 若本槽位驻留的是带记号保真文本的自定义属性值，取回规范化后的原始记号串。
    pub fn raw_custom_text(self) -> Option<String> {
        let pool = value_pool();
        match pool
            .values
            .get(self.0 as usize)
            .expect("ValuePoolId is always minted by the pool")
        {
            PoolEntry::Css { .. } => None,
            PoolEntry::Custom { raw, .. } => Some(raw.clone()),
        }
    }
}

impl fmt::Debug for ValuePoolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ValuePoolId({})", self.0)
    }
}

/// 紧凑 `Copy + Eq + Hash` 声明值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Value {
    /// 空值（例如 `--tw-empty:;`）。
    Empty,
    /// CSS-wide 关键字（`initial`/`inherit`/`unset`/`revert`/`revert-layer`）。
    Wide(CascadeWideKeyword),
    /// 无单位数值。
    Number(F32Bits),
    /// 百分比数值（`50%` 存 `50.0`）。
    Percentage(F32Bits),
    /// 带标准单位的量纲值。
    Dimension(F32Bits, CompactUnit),
    /// 内联颜色（sRGB RGBA8、`currentColor` 或系统色）。
    Color(CompactColor),
    /// 比例值（如 `16 / 9`）。
    Ratio(F32Bits, F32Bits),
    /// 驻留的标识符关键字（如 `flex`、`auto`、`solid`）。
    Ident(ValuePoolId),
    /// 驻留的 `var(...)` 表达式。
    Var(ValuePoolId),
    /// 驻留的 `calc()`/`min()`/`max()`/`clamp()` 表达式。
    Calc(ValuePoolId),
    /// 驻留的复合值（`oklch()`、`color-mix()`、列表、字符串、函数或自定义单位）。
    Complex(ValuePoolId),
    /// 驻留的自定义属性值（同时保留解析后的 [`CssValue`] 与记号邻接保真原文，供 `var()` 代换使用）。
    CustomRaw(ValuePoolId),
}

impl Value {
    pub(crate) fn try_from_css_with_raw(
        css: &CssValue,
        raw_value: Option<&str>,
    ) -> Result<Self, DeclInternError> {
        let raw_opt =
            raw_value.filter(|_| css_value_contains_var(css) || css_value_contains_attr(css));
        match css {
            CssValue::Var { .. } => Ok(Self::Var(intern_css_value(css, raw_opt)?)),
            CssValue::Calc(_) => Ok(Self::Calc(intern_css_value(css, raw_opt)?)),
            CssValue::Color(c)
                if raw_opt.is_some()
                    && !matches!(
                        c,
                        CssColor::Hex(_)
                            | CssColor::Named { .. }
                            | CssColor::CurrentColor
                            | CssColor::System(_)
                    ) =>
            {
                Ok(Self::Complex(intern_css_value(css, raw_opt)?))
            }
            CssValue::Function { .. }
            | CssValue::ParenBlock(_)
            | CssValue::BracketBlock(_)
            | CssValue::RawTokens(_)
            | CssValue::List { .. } => Ok(Self::Complex(intern_css_value(css, raw_opt)?)),
            _ => Self::try_from_css(css),
        }
    }

    /// 把解析器产出的 [`CssValue`] 压缩/驻留为紧凑 [`Value`]。
    ///
    /// # Errors
    ///
    /// 遇到非 `calc()` 数值上的 `NaN` / `±∞` 或复杂值驻留池满时返回 [`DeclInternError`]。
    pub(crate) fn try_from_css(css: &CssValue) -> Result<Self, DeclInternError> {
        match css {
            CssValue::Empty => Ok(Self::Empty),
            CssValue::Wide(kw) => Ok(Self::Wide(CascadeWideKeyword::from_css(*kw))),
            CssValue::Number(v) => {
                if !v.is_finite() {
                    return Err(DeclInternError::NonFiniteNumber);
                }
                if let Some(bits) = F32Bits::from_f64_exact(*v) {
                    Ok(Self::Number(bits))
                } else {
                    Ok(Self::Complex(intern_css_value(css, None)?))
                }
            }
            CssValue::Percentage(v) => {
                if !v.is_finite() {
                    return Err(DeclInternError::NonFiniteNumber);
                }
                if let Some(bits) = F32Bits::from_f64_exact(*v) {
                    Ok(Self::Percentage(bits))
                } else {
                    Ok(Self::Complex(intern_css_value(css, None)?))
                }
            }
            CssValue::Dimension { value, unit } => {
                if !value.is_finite() {
                    return Err(DeclInternError::NonFiniteNumber);
                }
                if let (Some(compact), Some(bits)) =
                    (CompactUnit::from_css(unit), F32Bits::from_f64_exact(*value))
                {
                    Ok(Self::Dimension(bits, compact))
                } else {
                    Ok(Self::Complex(intern_css_value(css, None)?))
                }
            }
            CssValue::Color(CssColor::Hex(rgba)) => Ok(Self::Color(CompactColor::Srgba(*rgba))),
            CssValue::Color(CssColor::Named { name, .. }) => {
                if let Some(id) = NamedColorId::from_name(name) {
                    Ok(Self::Color(CompactColor::Named(id)))
                } else {
                    Ok(Self::Complex(intern_css_value(css, None)?))
                }
            }
            CssValue::Color(CssColor::CurrentColor) => Ok(Self::Color(CompactColor::CurrentColor)),
            CssValue::Color(CssColor::System(sys)) => Ok(Self::Color(CompactColor::System(
                CascadeSystemColor::from_css(*sys),
            ))),
            CssValue::Color(_) => Ok(Self::Complex(intern_css_value(css, None)?)),
            CssValue::Ratio {
                numerator,
                denominator,
            } => {
                if !numerator.is_finite() || !denominator.is_finite() {
                    return Err(DeclInternError::NonFiniteNumber);
                }
                if let (Some(n), Some(d)) = (
                    F32Bits::from_f64_exact(*numerator),
                    F32Bits::from_f64_exact(*denominator),
                ) {
                    Ok(Self::Ratio(n, d))
                } else {
                    Ok(Self::Complex(intern_css_value(css, None)?))
                }
            }
            CssValue::Ident(_) => Ok(Self::Ident(intern_css_value(css, None)?)),
            CssValue::Var { .. } => Ok(Self::Var(intern_css_value(css, None)?)),
            CssValue::Calc(_) => Ok(Self::Calc(intern_css_value(css, None)?)),
            CssValue::String(_)
            | CssValue::Function { .. }
            | CssValue::ParenBlock(_)
            | CssValue::BracketBlock(_)
            | CssValue::RawTokens(_)
            | CssValue::List { .. }
            | CssValue::Delim(_)
            | CssValue::Hash(_) => Ok(Self::Complex(intern_css_value(css, None)?)),
        }
    }

    /// 把自定义属性的 [`CssValue`] 与规范化后的声明文本一起驻留，保留内部记号邻接边界
    /// （如 `1px+2px` 与 `1px + 2px`）及纯空白值 `" "`（非纯空白值的首尾空白按 CSS Syntax 3
    /// 声明消费规则剥离）。
    ///
    /// # Errors
    ///
    /// 遇到非 `calc()` 数值上的 `NaN` / `±∞` 或复杂值驻留池满时返回 [`DeclInternError`]。
    pub(crate) fn try_from_custom(
        css: &CssValue,
        raw_value: &str,
    ) -> Result<Self, DeclInternError> {
        if let CssValue::Wide(kw) = css {
            return Ok(Self::Wide(CascadeWideKeyword::from_css(*kw)));
        }
        if let Some(kw) = parse_custom_css_wide_keyword(raw_value) {
            return Ok(Self::Wide(kw));
        }
        if matches!(css, CssValue::Empty) && raw_value.is_empty() {
            return Ok(Self::Empty);
        }
        Ok(Self::CustomRaw(intern_custom_value(css, raw_value)?))
    }

    /// 若本值是含 `var()` 的驻留声明值或自定义属性值，取回记号保真文本以支持记号级 `var()` 代换。
    pub(crate) fn raw_var_text(self) -> Option<String> {
        match self {
            Self::Var(id) | Self::Calc(id) | Self::Complex(id) | Self::CustomRaw(id) => {
                id.raw_var_text()
            }
            _ => None,
        }
    }

    /// 若本值是自定义属性值，取回保留原始引号边界的作者原文（供 `CustomResolver` 遵循 CSS Custom Properties 1）。
    pub(crate) fn author_custom_text(self) -> Option<String> {
        match self {
            Self::CustomRaw(id) => id.author_custom_text(),
            _ => None,
        }
    }

    /// 若本值是经 [`Decl::parse_inline`] 驻留的自定义属性值，
    /// 返回其保留记号邻接与空白边界的规范化文本，供 `var()` 代换进 `calc()` 等上下文复解析。
    pub fn raw_custom_text(self) -> Option<String> {
        match self {
            Self::CustomRaw(id) => id.raw_custom_text(),
            _ => None,
        }
    }

    /// 还原为符号保留的 [`CssValue`]，供 crate 内部 resolve 阶段求值。
    pub(crate) fn to_css_value(self) -> CssValue {
        match self {
            Self::Empty => CssValue::Empty,
            Self::Wide(kw) => CssValue::Wide(kw.to_css()),
            Self::Number(v) => CssValue::Number(f64::from(v.to_f32())),
            Self::Percentage(v) => CssValue::Percentage(f64::from(v.to_f32())),
            Self::Dimension(v, u) => CssValue::Dimension {
                value: f64::from(v.to_f32()),
                unit: u.to_css(),
            },
            Self::Color(CompactColor::Srgba(rgba)) => CssValue::Color(CssColor::Hex(rgba)),
            Self::Color(CompactColor::Named(id)) => CssValue::Color(CssColor::Named {
                name: id.as_str(),
                rgba: id.rgba(),
            }),
            Self::Color(CompactColor::CurrentColor) => CssValue::Color(CssColor::CurrentColor),
            Self::Color(CompactColor::System(sys)) => {
                CssValue::Color(CssColor::System(sys.to_css()))
            }
            Self::Ratio(n, d) => CssValue::Ratio {
                numerator: f64::from(n.to_f32()),
                denominator: f64::from(d.to_f32()),
            },
            Self::Ident(id)
            | Self::Var(id)
            | Self::Calc(id)
            | Self::Complex(id)
            | Self::CustomRaw(id) => id.to_css_value(),
        }
    }
}

/// 一条级联声明：`property` + 紧凑 `value` + `important` 标志。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Decl {
    /// 目标属性（标准枚举或驻留自定义属性）。
    pub property: PropertyId,
    /// 符号保留的紧凑声明值。
    pub value: Value,
    /// 是否携带 `!important`。
    pub important: bool,
}

impl Decl {
    /// 直接构造一条级联声明。
    pub const fn new(property: PropertyId, value: Value, important: bool) -> Self {
        Self {
            property,
            value,
            important,
        }
    }

    /// 直接解析内联 CSS 声明文本并转换为紧凑 [`Decl`] 列表（不暴露内部解析器 AST 类型）。
    ///
    /// # Errors
    ///
    /// 声明语法非法、属性未收录、驻留容量超限或含非法非有限字面量时返回 [`DeclParseError`]。
    pub fn parse_inline(input: &str) -> Result<Vec<Self>, DeclParseError> {
        let parsed = parse_inline_style(input).map_err(|e| DeclParseError::Parse(e.to_string()))?;
        let mut out = Vec::with_capacity(parsed.len());
        for decl in &parsed {
            out.push(Self::try_from_parsed(decl)?);
        }
        Ok(out)
    }

    /// 把 `zenui-css` 解析出的 [`ParsedDeclaration`] 转为紧凑 [`Decl`]。
    ///
    /// 在写入全局自定义属性驻留表之前先完成属性校验、容量预检与值转换，
    /// 避免被拒绝的声明（如含非有限数值或触发值池上限）污染全局属性驻留表。
    ///
    /// # Errors
    ///
    /// 属性未收录、驻留容量超限，或遇到非 `calc()` 数值上的 `NaN` / `±∞` 时返回 [`DeclInternError`]。
    pub(crate) fn try_from_parsed(decl: &ParsedDeclaration) -> Result<Self, DeclInternError> {
        let std_prop = if PropertyId::is_valid_custom_name(&decl.property) {
            CustomPropId::check_capacity_for(&decl.property)?;
            None
        } else {
            let lower = if decl.property.bytes().any(|b| b.is_ascii_uppercase()) {
                std::borrow::Cow::Owned(decl.property.to_ascii_lowercase())
            } else {
                std::borrow::Cow::Borrowed(decl.property.as_str())
            };
            let Some(std_prop) = StandardProperty::from_css_name(lower.as_ref()) else {
                return Err(DeclInternError::UnknownProperty(decl.property.clone()));
            };
            Some(std_prop)
        };
        let value = if std_prop.is_none() {
            Value::try_from_custom(&decl.value, &decl.raw_value)?
        } else {
            Value::try_from_css_with_raw(&decl.value, Some(&decl.raw_value))?
        };
        let property = match std_prop {
            Some(p) => PropertyId::Standard(p),
            None => PropertyId::Custom(CustomPropId::try_intern(&decl.property)?),
        };
        Ok(Self {
            property,
            value,
            important: decl.important,
        })
    }
}

// 编译期静态断言：`Decl` 与 `Value` 必须满足 `Copy + Eq + Hash` 契约。
const _: () = {
    const fn assert_copy_eq_hash<T: Copy + Eq + std::hash::Hash>() {}
    assert_copy_eq_hash::<PropertyId>();
    assert_copy_eq_hash::<Value>();
    assert_copy_eq_hash::<Decl>();
};

/// 值池条目：保留符号级 `CssValue` 供 crate 内部级联求值还原，不向 Tier-1 公共面暴露 `zenui-css` 类型。
enum PoolEntry {
    Css {
        value: CssValue,
        raw: Option<String>,
    },
    Custom {
        value: CssValue,
        raw: String,
        author_raw: String,
    },
}

impl PoolEntry {
    fn css_value(&self) -> &CssValue {
        match self {
            Self::Css { value, .. } | Self::Custom { value, .. } => value,
        }
    }
}

pub(crate) fn css_value_contains_var(val: &CssValue) -> bool {
    match val {
        CssValue::Var { .. } => true,
        CssValue::Calc(expr) => calc_expr_contains_var(expr),
        CssValue::Color(c) => match c {
            CssColor::Rgb { r, g, b, alpha } => {
                css_value_contains_var(r)
                    || css_value_contains_var(g)
                    || css_value_contains_var(b)
                    || alpha.as_deref().is_some_and(css_value_contains_var)
            }
            CssColor::Hsl { h, s, l, alpha } => {
                css_value_contains_var(h)
                    || css_value_contains_var(s)
                    || css_value_contains_var(l)
                    || alpha.as_deref().is_some_and(css_value_contains_var)
            }
            CssColor::Oklch { l, c, h, alpha } => {
                css_value_contains_var(l)
                    || css_value_contains_var(c)
                    || css_value_contains_var(h)
                    || alpha.as_deref().is_some_and(css_value_contains_var)
            }
            CssColor::ColorMix { left, right, .. } => {
                css_value_contains_var(&left.color)
                    || left.percentage.as_ref().is_some_and(css_value_contains_var)
                    || css_value_contains_var(&right.color)
                    || right
                        .percentage
                        .as_ref()
                        .is_some_and(css_value_contains_var)
            }
            _ => false,
        },
        CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
            args.iter().any(css_value_contains_var)
        }
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            css_value_contains_var(inner)
        }
        CssValue::RawTokens(raw) => raw.to_ascii_lowercase().contains("var("),
        _ => false,
    }
}

/// 递归检测解析后的 [`CssValue`] 是否包含 `attr(...)` 函数调用。
pub(crate) fn css_value_contains_attr(val: &CssValue) -> bool {
    match val {
        CssValue::Function { name, args } => {
            name.eq_ignore_ascii_case("attr") || args.iter().any(css_value_contains_attr)
        }
        CssValue::List { items, .. } => items.iter().any(css_value_contains_attr),
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            css_value_contains_attr(inner)
        }
        CssValue::RawTokens(raw) => super::resolve_var::contains_attr_call_ascii(raw),
        _ => false,
    }
}

/// 将 CSS Color 4 系统色枚举映射为全小写标准 CSS 关键字名。
pub(crate) const fn system_color_css_lower(sys: zenui_css::value::SystemColor) -> &'static str {
    use zenui_css::value::SystemColor as S;
    match sys {
        S::Canvas => "canvas",
        S::CanvasText => "canvastext",
        S::LinkText => "linktext",
        S::VisitedText => "visitedtext",
        S::ActiveText => "activetext",
        S::ButtonFace => "buttonface",
        S::ButtonText => "buttontext",
        S::ButtonBorder => "buttonborder",
        S::Field => "field",
        S::FieldText => "fieldtext",
        S::Highlight => "highlight",
        S::HighlightText => "highlighttext",
        S::SelectedItem => "selecteditem",
        S::SelectedItemText => "selecteditemtext",
        S::Mark => "mark",
        S::MarkText => "marktext",
        S::GrayText => "graytext",
        S::AccentColor => "accentcolor",
        S::AccentColorText => "accentcolortext",
    }
}

/// 从属性无关值解析器产出的 [`CssValue`] 提取原始标识符文本（还原被提前归类为命名色、
/// 系统色或 `currentcolor` 的合法标识符，如 `field`、`canvas`、`mark`、`red`、`transparent`）。
pub(crate) fn extract_ident_text(v: &CssValue) -> Option<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    match v {
        CssValue::Ident(s) => Some(Cow::Borrowed(s.as_str())),
        CssValue::Color(CssColor::Named { name, .. }) => Some(Cow::Borrowed(*name)),
        CssValue::Color(CssColor::CurrentColor) => Some(Cow::Borrowed("currentcolor")),
        CssValue::Color(CssColor::System(sys)) => Some(Cow::Borrowed(system_color_css_lower(*sys))),
        _ => None,
    }
}

/// 提取合法的 CSS `<custom-ident>`（拒绝 CSS 全局关键字、`default` 及属性特定保留字）。
pub(crate) fn extract_custom_ident_excluding<'a>(
    v: &'a CssValue,
    extra_forbidden: &[&str],
) -> Option<std::borrow::Cow<'a, str>> {
    let text = extract_ident_text(v)?;
    let lower = text.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
    ) || extra_forbidden.contains(&lower.as_str())
    {
        return None;
    }
    Some(text)
}

fn calc_expr_contains_var(expr: &CalcExpr) -> bool {
    match expr {
        CalcExpr::Var { .. } => true,
        CalcExpr::Neg(a) => calc_expr_contains_var(a),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            calc_expr_contains_var(a) || calc_expr_contains_var(b)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => xs.iter().any(calc_expr_contains_var),
        CalcExpr::Clamp(a, b, c) => {
            calc_expr_contains_var(a) || calc_expr_contains_var(b) || calc_expr_contains_var(c)
        }
        CalcExpr::MathFn { args, .. } => args.iter().any(|a| match a {
            zenui_css::value::CalcMathArg::Expr(e) => calc_expr_contains_var(e),
            zenui_css::value::CalcMathArg::Keyword(_) => false,
        }),
        _ => false,
    }
}

struct ValuePool {
    by_key: HashMap<String, u32>,
    values: Vec<PoolEntry>,
}

static VALUE_POOL: OnceLock<Mutex<ValuePool>> = OnceLock::new();

fn value_pool() -> std::sync::MutexGuard<'static, ValuePool> {
    VALUE_POOL
        .get_or_init(|| {
            Mutex::new(ValuePool {
                by_key: HashMap::new(),
                values: Vec::new(),
            })
        })
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn intern_css_value(
    value: &CssValue,
    raw_value: Option<&str>,
) -> Result<ValuePoolId, DeclInternError> {
    let mut key = String::new();
    encode_css_value(value, &mut key)?;
    let canon_raw = raw_value.map(|r| canonicalize_raw_tokens(r).unwrap_or_else(|_| r.to_owned()));
    if let Some(ref raw) = canon_raw {
        use std::fmt::Write;
        let _ = write!(key, "|VRAW:{}:{raw}", raw.len());
    }
    let mut pool = value_pool();
    if let Some(&id) = pool.by_key.get(&key) {
        return Ok(ValuePoolId(id));
    }
    if pool.values.len() >= MAX_INTERNED_VALUES {
        return Err(DeclInternError::ValueCapacity);
    }
    let id = pool.values.len() as u32;
    pool.values.push(PoolEntry::Css {
        value: value.clone(),
        raw: canon_raw,
    });
    pool.by_key.insert(key, id);
    Ok(ValuePoolId(id))
}

fn intern_custom_value(value: &CssValue, raw_value: &str) -> Result<ValuePoolId, DeclInternError> {
    use std::fmt::Write;
    // 先编码 AST 校验非 `calc()` 数值的有限性，确保含非法非有限字面量的自定义属性与标准属性同样被拒绝且不污染驻留表。
    let mut css_key = String::new();
    encode_css_value(value, &mut css_key)?;
    let canonical_raw = canonicalize_raw_tokens(raw_value).unwrap_or_else(|_| raw_value.to_owned());
    let author_raw = preserve_custom_author_raw(raw_value);
    let mut key =
        String::with_capacity(canonical_raw.len() + author_raw.len() + css_key.len() + 24);
    let _ = write!(
        key,
        "RAW:{}:{canonical_raw}|AUTH:{}:{author_raw}|{css_key}",
        canonical_raw.len(),
        author_raw.len()
    );
    let mut pool = value_pool();
    if let Some(&id) = pool.by_key.get(&key) {
        return Ok(ValuePoolId(id));
    }
    if pool.values.len() >= MAX_INTERNED_VALUES {
        return Err(DeclInternError::ValueCapacity);
    }
    let id = pool.values.len() as u32;
    pool.values.push(PoolEntry::Custom {
        value: value.clone(),
        raw: canonical_raw,
        author_raw,
    });
    pool.by_key.insert(key, id);
    Ok(ValuePoolId(id))
}

fn preserve_custom_author_raw(raw_value: &str) -> String {
    if raw_value.is_empty() {
        return String::new();
    }
    let Ok(tokens) = zenui_css::lexer::tokenize(raw_value) else {
        return raw_value.trim().to_owned();
    };
    if tokens.is_empty() {
        return String::new();
    }
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, zenui_css::lexer::CssToken::Whitespace));
    let Some(first) = start else {
        return " ".to_owned();
    };
    let last = tokens
        .iter()
        .rposition(|t| !matches!(t.token, zenui_css::lexer::CssToken::Whitespace))
        .unwrap_or(first);
    let mut out = String::with_capacity(raw_value.len());
    let mut prev_tok: Option<&zenui_css::lexer::CssToken> = None;
    for tok in &tokens[first..=last] {
        if matches!(tok.token, zenui_css::lexer::CssToken::Whitespace) {
            if !matches!(prev_tok, Some(zenui_css::lexer::CssToken::Whitespace)) {
                out.push_str(&raw_value[tok.span.offset..tok.span.offset + tok.span.len]);
            }
            prev_tok = Some(&tok.token);
        } else {
            if let Some(prev) = prev_tok
                && super::resolve_var::needs_css_comment_separator(prev, &tok.token)
            {
                out.push_str("/**/");
            }
            out.push_str(&raw_value[tok.span.offset..tok.span.offset + tok.span.len]);
            prev_tok = Some(&tok.token);
        }
    }
    out
}

fn write_finite_f64_key(v: f64, out: &mut String) -> Result<(), DeclInternError> {
    if !v.is_finite() {
        return Err(DeclInternError::NonFiniteNumber);
    }
    let canon = if v == 0.0 { 0.0_f64 } else { v };
    use std::fmt::Write;
    let _ = write!(out, "{:016x}", canon.to_bits());
    Ok(())
}

/// `calc()` 内部数字保留 IEEE 754 符号位，确保 `-0` 与 `+0` 在 `atan2()`/`min()`/`round()` 中不被池化混淆。
fn write_calc_f64_key(v: f64, out: &mut String) -> Result<(), DeclInternError> {
    if !v.is_finite() {
        return Err(DeclInternError::NonFiniteNumber);
    }
    use std::fmt::Write;
    let _ = write!(out, "{:016x}", v.to_bits());
    Ok(())
}

fn encode_css_value(val: &CssValue, out: &mut String) -> Result<(), DeclInternError> {
    use std::fmt::Write;
    match val {
        CssValue::Empty => out.push_str("E;"),
        CssValue::Wide(w) => {
            let _ = write!(out, "W{w:?};");
        }
        CssValue::Ident(s) => {
            let _ = write!(out, "I{}:{s};", s.len());
        }
        CssValue::String(s) => {
            let _ = write!(out, "S{}:{s};", s.len());
        }
        CssValue::Number(v) => {
            out.push('N');
            write_finite_f64_key(*v, out)?;
            out.push(';');
        }
        CssValue::Percentage(v) => {
            out.push('P');
            write_finite_f64_key(*v, out)?;
            out.push(';');
        }
        CssValue::Dimension { value, unit } => {
            out.push('D');
            write_finite_f64_key(*value, out)?;
            let u = unit.as_str();
            let _ = write!(out, ":{}:{u};", u.len());
        }
        CssValue::Color(c) => encode_color(c, out)?,
        CssValue::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            let _ = write!(out, "V{}:{name}(", name.len());
            if let Some(fb) = fallback {
                out.push('1');
                encode_css_value(fb, out)?;
            } else {
                out.push('0');
            }
            if let Some(raw) = fallback_raw {
                let _ = write!(out, "|R{}:{raw}", raw.len());
            } else {
                out.push_str("|R0");
            }
            out.push(')');
        }
        CssValue::Calc(expr) => {
            out.push_str("C(");
            encode_calc(expr, out)?;
            out.push(')');
        }
        CssValue::Ratio {
            numerator,
            denominator,
        } => {
            out.push('R');
            write_finite_f64_key(*numerator, out)?;
            out.push('/');
            write_finite_f64_key(*denominator, out)?;
            out.push(';');
        }
        CssValue::Function { name, args } => {
            let _ = write!(out, "F{}:{name}[{}:", name.len(), args.len());
            for a in args {
                encode_css_value(a, out)?;
            }
            out.push(']');
        }
        CssValue::ParenBlock(inner) => {
            out.push_str("BP(");
            encode_css_value(inner, out)?;
            out.push(')');
        }
        CssValue::BracketBlock(inner) => {
            out.push_str("BB[");
            encode_css_value(inner, out)?;
            out.push(']');
        }
        CssValue::RawTokens(raw) => {
            let _ = write!(out, "T{}:{raw};", raw.len());
        }
        CssValue::List { separator, items } => {
            let sep = match separator {
                ListSeparator::Space => ' ',
                ListSeparator::Comma => ',',
            };
            let _ = write!(out, "L{sep}[{}:", items.len());
            for item in items {
                encode_css_value(item, out)?;
            }
            out.push(']');
        }
        CssValue::Delim(ch) => {
            let _ = write!(out, "X{ch};");
        }
        CssValue::Hash(h) => {
            let _ = write!(out, "H{}:{h};", h.len());
        }
    }
    Ok(())
}

fn encode_color(color: &CssColor, out: &mut String) -> Result<(), DeclInternError> {
    use std::fmt::Write;
    match color {
        CssColor::Hex(rgba) => {
            let _ = write!(
                out,
                "KH{:02x}{:02x}{:02x}{:02x};",
                rgba[0], rgba[1], rgba[2], rgba[3]
            );
        }
        CssColor::Named { name, .. } => {
            let _ = write!(out, "KN{}:{name};", name.len());
        }
        CssColor::CurrentColor => out.push_str("KC;"),
        CssColor::System(sys) => {
            let _ = write!(out, "KS{sys:?};");
        }
        CssColor::Rgb { r, g, b, alpha } => {
            out.push_str("KR(");
            encode_css_value(r, out)?;
            encode_css_value(g, out)?;
            encode_css_value(b, out)?;
            encode_opt_value(alpha.as_deref(), out)?;
            out.push(')');
        }
        CssColor::Hsl { h, s, l, alpha } => {
            out.push_str("KL(");
            encode_css_value(h, out)?;
            encode_css_value(s, out)?;
            encode_css_value(l, out)?;
            encode_opt_value(alpha.as_deref(), out)?;
            out.push(')');
        }
        CssColor::Oklch { l, c, h, alpha } => {
            out.push_str("KO(");
            encode_css_value(l, out)?;
            encode_css_value(c, out)?;
            encode_css_value(h, out)?;
            encode_opt_value(alpha.as_deref(), out)?;
            out.push(')');
        }
        CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        } => {
            let _ = write!(out, "KM{space:?}:{hue_method:?}(");
            encode_mix_stop(left, out)?;
            encode_mix_stop(right, out)?;
            out.push(')');
        }
    }
    Ok(())
}

fn encode_opt_value(val: Option<&CssValue>, out: &mut String) -> Result<(), DeclInternError> {
    if let Some(v) = val {
        out.push('1');
        encode_css_value(v, out)?;
    } else {
        out.push('0');
    }
    Ok(())
}

fn encode_mix_stop(stop: &ColorMixStop, out: &mut String) -> Result<(), DeclInternError> {
    encode_css_value(&stop.color, out)?;
    encode_opt_value(stop.percentage.as_ref(), out)
}

fn encode_calc(expr: &CalcExpr, out: &mut String) -> Result<(), DeclInternError> {
    use std::fmt::Write;
    match expr {
        CalcExpr::Number(v) => {
            out.push('n');
            write_calc_f64_key(*v, out)?;
            out.push(';');
        }
        CalcExpr::Const(c) => {
            let _ = write!(out, "k{c:?};");
        }
        CalcExpr::Percentage(v) => {
            out.push('p');
            write_calc_f64_key(*v, out)?;
        }
        CalcExpr::Dimension { value, unit } => {
            out.push('d');
            write_calc_f64_key(*value, out)?;
            let u = unit.as_str();
            let _ = write!(out, ":{}:{u};", u.len());
        }
        CalcExpr::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            let _ = write!(out, "v{}:{name}(", name.len());
            encode_opt_value(fallback.as_deref(), out)?;
            if let Some(raw) = fallback_raw {
                let _ = write!(out, "|R{}:{raw}", raw.len());
            } else {
                out.push_str("|R0");
            }
            out.push(')');
        }
        CalcExpr::Neg(a) => {
            out.push_str("neg(");
            encode_calc(a, out)?;
            out.push(')');
        }
        CalcExpr::Add(a, b) => {
            out.push_str("add(");
            encode_calc(a, out)?;
            out.push(',');
            encode_calc(b, out)?;
            out.push(')');
        }
        CalcExpr::Sub(a, b) => {
            out.push_str("sub(");
            encode_calc(a, out)?;
            out.push(',');
            encode_calc(b, out)?;
            out.push(')');
        }
        CalcExpr::Mul(a, b) => {
            out.push_str("mul(");
            encode_calc(a, out)?;
            out.push(',');
            encode_calc(b, out)?;
            out.push(')');
        }
        CalcExpr::Div(a, b) => {
            out.push_str("div(");
            encode_calc(a, out)?;
            out.push(',');
            encode_calc(b, out)?;
            out.push(')');
        }
        CalcExpr::Min(xs) => {
            let _ = write!(out, "min[{}", xs.len());
            for x in xs {
                out.push(',');
                encode_calc(x, out)?;
            }
            out.push(']');
        }
        CalcExpr::Max(xs) => {
            let _ = write!(out, "max[{}", xs.len());
            for x in xs {
                out.push(',');
                encode_calc(x, out)?;
            }
            out.push(']');
        }
        CalcExpr::Clamp(a, b, c) => {
            out.push_str("clamp(");
            encode_calc(a, out)?;
            out.push(',');
            encode_calc(b, out)?;
            out.push(',');
            encode_calc(c, out)?;
            out.push(')');
        }
        CalcExpr::MathFn { name, args } => {
            let _ = write!(out, "mfn{}:{name}[{}", name.len(), args.len());
            for arg in args {
                out.push(',');
                match arg {
                    zenui_css::value::CalcMathArg::Keyword(kw) => {
                        let _ = write!(out, "k{}:{kw}", kw.len());
                    }
                    zenui_css::value::CalcMathArg::Expr(e) => {
                        out.push('e');
                        encode_calc(e, out)?;
                    }
                }
            }
            out.push(']');
        }
    }
    Ok(())
}

/// 当自定义属性原文仅包含单个 CSS 全局关键字记号（忽略首尾空白与注释）时识别为 [`CascadeWideKeyword`]。
fn parse_custom_css_wide_keyword(raw: &str) -> Option<CascadeWideKeyword> {
    use zenui_css::lexer::{CssToken, tokenize};
    let tokens = tokenize(raw).ok()?;
    let mut single: Option<&str> = None;
    for tok in &tokens {
        match &tok.token {
            CssToken::Whitespace => continue,
            CssToken::Ident(ident) if single.is_none() => single = Some(ident.as_str()),
            _ => return None,
        }
    }
    let kw = single?;
    if kw.eq_ignore_ascii_case("initial") {
        Some(CascadeWideKeyword::Initial)
    } else if kw.eq_ignore_ascii_case("inherit") {
        Some(CascadeWideKeyword::Inherit)
    } else if kw.eq_ignore_ascii_case("unset") {
        Some(CascadeWideKeyword::Unset)
    } else if kw.eq_ignore_ascii_case("revert") {
        Some(CascadeWideKeyword::Revert)
    } else if kw.eq_ignore_ascii_case("revert-layer") {
        Some(CascadeWideKeyword::RevertLayer)
    } else {
        None
    }
}
