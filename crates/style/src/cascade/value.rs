//! 紧凑 `Copy + Eq` 级联声明值与有界值驻留池。
//!
//! 级联和失效路径以值语义复制和比较 [`Decl`]，不在热路径持有堆分配的 AST。
//! 标量、长度、颜色与 CSS-wide 关键字直接内联存放在 [`Value`] 中（原始声明数值
//! 以规范化 [`F32Bits`] 压缩以保持 `Decl` 在 24 字节内；resolve 阶段产出计算样式
//! 时再按设计约定落成定点整数与 RGBA8）；符号表达式（`var()`、`calc()`、
//! `color-mix()`、`oklch()`、列表与函数）经有界池 [`ValuePoolId`] 驻留，既维持
//! `Decl: Copy + Eq + Hash`，也保持解析阶段不折叠符号值的不变量，供 resolve 阶段
//! 无损取回完整 [`CssValue`]。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{OnceLock, PoisonError, RwLock, RwLockWriteGuard};

#[cfg(feature = "runtime-css")]
use zenui_css_ir::parser::ParsedDeclaration;
use zenui_css_ir::value::{
    CssColor, CssValue, CssWideKeyword, SystemColor, Unit, lookup_named_color_index,
    named_color_by_index,
};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::parser::parse_inline_style;
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::value::canonicalize_raw_tokens;

#[cfg(feature = "runtime-css")]
use super::property::StandardProperty;
use super::property::{
    CustomPropId, InternCapacityError, PropInternerBatchGuard, PropertyId, PropertyInternError,
};
use super::slab::ChunkedSlab;
use super::value_encode::encode_css_value;

/// 复杂值驻留池的容量上限，防止动态样式输入造成无界内存增长。
pub const MAX_INTERNED_VALUES: usize = 131_072;

/// 复杂值驻留池单条原始值的最大字节数（与变量展开上限对齐）。
pub const MAX_INTERNED_VALUE_BYTES: usize = 65_536;

/// 值驻留池单条规范化组合编码键的最大字节数。
pub(crate) const MAX_ENCODED_KEY_BYTES: usize = MAX_INTERNED_VALUE_BYTES * 4;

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
    pub(crate) fn from_css(unit: &Unit) -> Option<Self> {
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

    #[cfg(any(feature = "blob-encode", all(test, feature = "runtime-css")))]
    pub(crate) const fn raw_index(self) -> u8 {
        self.0
    }

    pub(crate) fn from_raw_index(idx: u8) -> Option<Self> {
        named_color_by_index(idx).map(|_| Self(idx))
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

    #[inline]
    fn entry(self) -> &'static PoolEntry {
        VALUE_SLAB
            .get(self.0 as usize)
            .expect("ValuePoolId is always minted by the pool")
    }

    /// 无锁只读借用驻留的完整 [`CssValue`]（零克隆、零锁）。
    #[inline]
    pub(crate) fn css_value_ref(self) -> &'static CssValue {
        self.entry().css_value()
    }

    /// 无锁借用用于 `var()` 记号级代换的规范化原始文本（零分配）。
    #[inline]
    pub(crate) fn raw_var_text_ref(self) -> Option<&'static str> {
        match self.entry() {
            PoolEntry::Css { raw, .. } => raw.as_deref(),
            PoolEntry::Custom { raw, .. } => Some(raw.as_str()),
        }
    }

    /// 无锁借用保留原始引号边界的自定义属性作者原文（零分配）。
    #[cfg(feature = "runtime-css")]
    #[inline]
    pub(crate) fn author_custom_text_ref(self) -> Option<&'static str> {
        match self.entry() {
            PoolEntry::Css { .. } => None,
            PoolEntry::Custom { author_raw, .. } => Some(author_raw.as_str()),
        }
    }

    /// 若本槽位驻留的是带记号保真文本的自定义属性值，取回规范化后的原始记号串。
    pub fn raw_custom_text(self) -> Option<String> {
        match self.entry() {
            PoolEntry::Css { .. } => None,
            PoolEntry::Custom { raw, .. } => Some(raw.clone()),
        }
    }

    /// 该驻留值是否包含 `var(...)` 或 `attr(...)`（驻留时预计算，读路径 O(1) 无锁）。
    #[inline]
    pub(crate) fn has_var_or_attr(self) -> bool {
        match self.entry() {
            PoolEntry::Css {
                has_var_or_attr, ..
            } => *has_var_or_attr,
            PoolEntry::Custom {
                has_var_or_attr, ..
            } => *has_var_or_attr,
        }
    }

    /// 若该驻留值为无回退的单一 `var(--name)` 调用，返回其自定义属性名与已缓存的 [`CustomPropId`]
    /// （未曾驻留的名称绝不写入全局表，仅在命中已驻留句柄后写入只读缓存）。
    #[inline]
    pub(crate) fn direct_var(self) -> Option<(&'static str, Option<CustomPropId>)> {
        let PoolEntry::Css {
            direct_var: Some((name, cached_id)),
            ..
        } = self.entry()
        else {
            return None;
        };
        if let Some(&id) = cached_id.get() {
            return Some((name.as_ref(), Some(id)));
        }
        if let Some(id) = CustomPropId::lookup_existing(name) {
            let _ = cached_id.set(id);
            return Some((name.as_ref(), Some(id)));
        }
        Some((name.as_ref(), None))
    }

    /// 只读快照本槽位内容，供 `ZCS1`/`ZCI1` 编译期二进制编码器读取。
    #[cfg(any(feature = "blob-encode", all(test, feature = "runtime-css")))]
    pub(crate) fn snapshot_entry(self) -> PoolEntrySnapshot<'static> {
        match self.entry() {
            PoolEntry::Css { value, raw, .. } => PoolEntrySnapshot::Css {
                value,
                raw: raw.as_deref(),
            },
            PoolEntry::Custom {
                value,
                raw,
                author_raw,
                has_var_or_attr,
            } => PoolEntrySnapshot::Custom {
                value,
                raw: raw.as_str(),
                author_raw: author_raw.as_str(),
                has_var_or_attr: *has_var_or_attr,
            },
        }
    }
}

/// 驻留值池条目的只读快照视图（供编译期二进制编码器使用）。
#[cfg(any(feature = "blob-encode", all(test, feature = "runtime-css")))]
pub(crate) enum PoolEntrySnapshot<'a> {
    Css {
        value: &'a CssValue,
        raw: Option<&'a str>,
    },
    Custom {
        value: &'a CssValue,
        raw: &'a str,
        author_raw: &'a str,
        has_var_or_attr: bool,
    },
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

#[cfg(feature = "runtime-css")]
fn is_color_only_property(prop: StandardProperty) -> bool {
    use StandardProperty as P;
    matches!(
        prop,
        P::Color
            | P::BackgroundColor
            | P::BorderColor
            | P::BorderInlineColor
            | P::BorderBlockColor
            | P::BorderInlineStartColor
            | P::BorderInlineEndColor
            | P::BorderBlockStartColor
            | P::BorderBlockEndColor
            | P::BorderTopColor
            | P::BorderRightColor
            | P::BorderBottomColor
            | P::BorderLeftColor
            | P::OutlineColor
            | P::TextDecorationColor
            | P::AccentColor
            | P::CaretColor
            | P::Fill
            | P::Stroke
            | P::ScrollbarColor
    )
}

impl Value {
    #[cfg(all(test, feature = "runtime-css"))]
    pub(crate) fn try_from_css_with_raw(
        css: &CssValue,
        raw_value: Option<&str>,
    ) -> Result<Self, DeclInternError> {
        PreparedValue::prepare_css_with_raw(css, raw_value)?.commit_single()
    }

    /// 把解析器产出的 [`CssValue`] 压缩/驻留为紧凑 [`Value`]。
    ///
    /// # Errors
    ///
    /// 遇到非 `calc()` 数值上的 `NaN` / `±∞` 或复杂值驻留池满时返回 [`DeclInternError`]。
    #[cfg(all(test, feature = "runtime-css"))]
    pub(crate) fn try_from_css(css: &CssValue) -> Result<Self, DeclInternError> {
        PreparedValue::prepare_css(css)?.commit_single()
    }

    /// 无锁借用含 `var()`/`attr()` 的规范化原始文本（零堆分配）。
    #[inline]
    pub(crate) fn raw_var_text_ref(self) -> Option<&'static str> {
        match self {
            Self::Var(id) | Self::Calc(id) | Self::Complex(id) | Self::CustomRaw(id) => {
                id.raw_var_text_ref()
            }
            _ => None,
        }
    }

    /// 若本值是含 `var()` 的驻留声明值或自定义属性值，取回记号保真文本以支持记号级 `var()` 代换。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn raw_var_text(self) -> Option<String> {
        self.raw_var_text_ref().map(str::to_owned)
    }

    /// 无锁借用自定义属性保留原始引号边界的作者原文（零堆分配）。
    #[cfg(feature = "runtime-css")]
    #[inline]
    pub(crate) fn author_custom_text_ref(self) -> Option<&'static str> {
        match self {
            Self::CustomRaw(id) => id.author_custom_text_ref(),
            _ => None,
        }
    }

    /// 若本值是自定义属性值，取回保留原始引号边界的作者原文（供 `CustomResolver` 遵循 CSS Custom Properties 1）。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn author_custom_text(self) -> Option<String> {
        self.author_custom_text_ref().map(str::to_owned)
    }

    /// O(1) 无锁检查该声明值是否含 `var(...)` 或 `attr(...)`。
    #[inline]
    pub(crate) fn has_var_or_attr(self) -> bool {
        match self {
            Self::Var(_) => true,
            Self::Calc(id) | Self::Complex(id) | Self::CustomRaw(id) => id.has_var_or_attr(),
            _ => false,
        }
    }

    /// 若该值为无回退的单一 `var(--name)`，返回属性名与可选已驻留句柄（零锁零分配）。
    #[inline]
    pub(crate) fn direct_var(self) -> Option<(&'static str, Option<CustomPropId>)> {
        match self {
            Self::Var(id) => id.direct_var(),
            _ => None,
        }
    }

    /// 若本值是经 `Decl::parse_inline` 或静态 IR 驻留的自定义属性值，
    /// 返回其保留记号邻接与空白边界的规范化文本，供 `var()` 代换进 `calc()` 等上下文复解析。
    pub fn raw_custom_text(self) -> Option<String> {
        match self {
            Self::CustomRaw(id) => id.raw_custom_text(),
            _ => None,
        }
    }

    /// 若本值由全局值池承载，返回其稳定句柄编号，供运行期 `CURRENT` 复核按池条目去重。
    #[cfg(feature = "runtime-css")]
    #[inline]
    pub(crate) fn pool_id_raw(self) -> Option<u32> {
        match self {
            Self::Ident(id)
            | Self::Var(id)
            | Self::Calc(id)
            | Self::Complex(id)
            | Self::CustomRaw(id) => Some(id.0),
            _ => None,
        }
    }

    /// 借用或构造符号保留的 [`CssValue`]：所有驻留值直接返回 `Cow::Borrowed(&'static CssValue)`，零克隆零锁。
    #[inline]
    pub(crate) fn to_css_value_cow(self) -> Cow<'static, CssValue> {
        match self {
            Self::Empty => Cow::Owned(CssValue::Empty),
            Self::Wide(kw) => Cow::Owned(CssValue::Wide(kw.to_css())),
            Self::Number(v) => Cow::Owned(CssValue::Number(f64::from(v.to_f32()))),
            Self::Percentage(v) => Cow::Owned(CssValue::Percentage(f64::from(v.to_f32()))),
            Self::Dimension(v, u) => Cow::Owned(CssValue::Dimension {
                value: f64::from(v.to_f32()),
                unit: u.to_css(),
            }),
            Self::Color(CompactColor::Srgba(rgba)) => {
                Cow::Owned(CssValue::Color(CssColor::Hex(rgba)))
            }
            Self::Color(CompactColor::Named(id)) => Cow::Owned(CssValue::Color(CssColor::Named {
                name: id.as_str(),
                rgba: id.rgba(),
                raw: None,
            })),
            Self::Color(CompactColor::CurrentColor) => {
                Cow::Owned(CssValue::Color(CssColor::CurrentColor(None)))
            }
            Self::Color(CompactColor::System(sys)) => {
                Cow::Owned(CssValue::Color(CssColor::System {
                    color: sys.to_css(),
                    raw: None,
                }))
            }
            Self::Ratio(n, d) => Cow::Owned(CssValue::Ratio {
                numerator: f64::from(n.to_f32()),
                denominator: f64::from(d.to_f32()),
            }),
            Self::Ident(id)
            | Self::Var(id)
            | Self::Calc(id)
            | Self::Complex(id)
            | Self::CustomRaw(id) => Cow::Borrowed(id.css_value_ref()),
        }
    }

    /// 还原为符号保留的 [`CssValue`]，供 crate 内部 resolve 阶段求值。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn to_css_value(self) -> CssValue {
        self.to_css_value_cow().into_owned()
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

/// 原子提交整张样式表声明、自定义属性名与关系复合选择器后的三元组结果。
#[cfg(feature = "runtime-css")]
pub(crate) type CommittedSheetBatch = (
    Vec<Decl>,
    Vec<CustomPropId>,
    Vec<super::relation::CompoundId>,
);

/// 原子提交二进制载荷三张本地表后的三元组句柄表。
pub(crate) type CommittedBlobTables = (
    Vec<CustomPropId>,
    Vec<ValuePoolId>,
    Vec<super::relation::CompoundId>,
);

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
    #[cfg(feature = "runtime-css")]
    pub fn parse_inline(input: &str) -> Result<Vec<Self>, DeclParseError> {
        let parsed = parse_inline_style(input).map_err(|e| DeclParseError::Parse(e.to_string()))?;
        let mut prepared = Vec::with_capacity(parsed.len());
        for decl in &parsed {
            prepared.push(Self::prepare_from_parsed(decl)?);
        }
        let (decls, _) = Self::commit_prepared_batch(prepared, &[])?;
        Ok(decls)
    }

    /// 零副作用预备单条声明（校验属性名、有限性、原始字节与编码键上限），不写入任何全局驻留表。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn prepare_from_parsed(
        decl: &ParsedDeclaration,
    ) -> Result<PreparedDecl, DeclInternError> {
        Self::prepare_from_parts(&decl.property, &decl.value, &decl.raw_value, decl.important)
    }

    /// 零副作用预备单条 `(property, css, raw_value, important)` 声明。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn prepare_from_parts(
        property: &str,
        css: &CssValue,
        raw_value: &str,
        important: bool,
    ) -> Result<PreparedDecl, DeclInternError> {
        Self::prepare_from_parts_checked(property, css, raw_value, important, true)
    }

    /// 零副作用预备单条声明；`check_global_capacity` 为 `false` 时仅执行确定性字节与键长上限校验，
    /// 不获取全局驻留表锁。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn prepare_from_parts_checked(
        property: &str,
        css: &CssValue,
        raw_value: &str,
        important: bool,
        check_global_capacity: bool,
    ) -> Result<PreparedDecl, DeclInternError> {
        if PropertyId::is_valid_custom_name(property) {
            if check_global_capacity {
                CustomPropId::check_capacity_for(property)?;
            } else if property.len() > super::property::MAX_INTERNED_NAME_BYTES {
                return Err(DeclInternError::PropertyCapacity(InternCapacityError));
            }
            let value = PreparedValue::prepare_custom(css, raw_value)?;
            return Ok(PreparedDecl {
                property: PreparedProp::Custom(property.to_owned()),
                value,
                important,
            });
        }
        let lower = if property.bytes().any(|b| b.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(property.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(property)
        };
        let Some(std_prop) = StandardProperty::from_css_name(lower.as_ref()) else {
            return Err(DeclInternError::UnknownProperty(property.to_owned()));
        };
        let value = PreparedValue::prepare_for_prop(std_prop, css, Some(raw_value))?;
        Ok(PreparedDecl {
            property: PreparedProp::Standard(std_prop),
            value,
            important,
        })
    }

    /// 按固定锁序（`PROP_INTERNER -> VALUE_POOL`）原子提交整批已预备声明及额外自定义属性名；
    /// 任一表容量不足时零写入返回 `Err`。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn commit_prepared_batch(
        prepared: Vec<PreparedDecl>,
        extra_custom_props: &[&str],
    ) -> Result<(Vec<Self>, Vec<CustomPropId>), DeclInternError> {
        let (decls, extra_ids, _) =
            Self::commit_prepared_sheet_batch(prepared, extra_custom_props, &[]).map_err(
                |err| match err {
                    super::sheet::SheetParseError::Intern(e) => e,
                    _ => unreachable!("empty relation compounds cannot trigger RelationCapacity"),
                },
            )?;
        Ok((decls, extra_ids))
    }

    /// 按固定锁序（`PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`）原子提交整批声明、
    /// `@property` 属性名与纯局部关系复合选择器；任一池容量不足时三池均零写入返回 `Err`。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn commit_prepared_sheet_batch(
        prepared: Vec<PreparedDecl>,
        extra_custom_props: &[&str],
        staged_compounds: &[zenui_css_ir::selector::CompoundSelector],
    ) -> Result<CommittedSheetBatch, super::sheet::SheetParseError> {
        let needs_prop_lock = !extra_custom_props.is_empty()
            || prepared
                .iter()
                .any(|d| matches!(d.property, PreparedProp::Custom(_)));
        let needs_pool_lock = prepared
            .iter()
            .any(|d| matches!(d.value, PreparedValue::Pool { .. }));
        let needs_rel_lock = !staged_compounds.is_empty();

        let mut prop_guard = needs_prop_lock.then(PropInternerBatchGuard::lock);
        if let Some(ref guard) = prop_guard {
            let names = prepared
                .iter()
                .filter_map(|d| match &d.property {
                    PreparedProp::Custom(name) => Some(name.as_str()),
                    PreparedProp::Standard(_) => None,
                })
                .chain(extra_custom_props.iter().copied());
            guard
                .check_batch(names)
                .map_err(|e| super::sheet::SheetParseError::Intern(e.into()))?;
        }

        let mut pool_guard = needs_pool_lock.then(value_pool_write);
        if let Some(ref pool) = pool_guard {
            let mut new_keys = HashSet::new();
            for decl in &prepared {
                if let PreparedValue::Pool { key, .. } = &decl.value
                    && !pool.by_key.contains_key(key)
                {
                    new_keys.insert(key.as_str());
                }
            }
            if pool
                .len
                .checked_add(new_keys.len())
                .is_none_or(|total| total > MAX_INTERNED_VALUES)
            {
                return Err(super::sheet::SheetParseError::Intern(
                    DeclInternError::ValueCapacity,
                ));
            }
        }

        let mut rel_guard = needs_rel_lock.then(super::relation::RelationPoolBatchGuard::lock);
        if let Some(ref guard) = rel_guard {
            guard.check_batch(staged_compounds)?;
        }

        let mut out = Vec::with_capacity(prepared.len());
        for decl in prepared {
            let property = match decl.property {
                PreparedProp::Standard(p) => PropertyId::Standard(p),
                PreparedProp::Custom(name) => PropertyId::Custom(
                    prop_guard
                        .as_mut()
                        .expect("prop guard acquired when custom props present")
                        .intern_infallible(&name),
                ),
            };
            let value = match decl.value {
                PreparedValue::Inline(v) => v,
                PreparedValue::Pool { tag, key, entry } => {
                    let pool = pool_guard
                        .as_mut()
                        .expect("pool guard acquired when pool values present");
                    tag.wrap(intern_pool_entry_infallible(pool, key, entry))
                }
            };
            out.push(Self {
                property,
                value,
                important: decl.important,
            });
        }
        let mut extra_ids = Vec::with_capacity(extra_custom_props.len());
        if !extra_custom_props.is_empty() {
            let guard = prop_guard
                .as_mut()
                .expect("prop guard acquired when extra custom props present");
            for name in extra_custom_props {
                extra_ids.push(guard.intern_infallible(name));
            }
        }
        let mut compound_ids = Vec::with_capacity(staged_compounds.len());
        if !staged_compounds.is_empty() {
            let guard = rel_guard
                .as_mut()
                .expect("relation guard acquired when staged compounds present");
            for comp in staged_compounds {
                compound_ids.push(guard.intern_infallible(comp.clone()));
            }
        }
        Ok((out, extra_ids, compound_ids))
    }

    /// 按固定锁序（`PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`）一次性原子提交
    /// 编译期二进制载荷（`ZCS1`/`ZCI1`）解码出的本地表，任一池容量不足时三池均零写入。
    pub(crate) fn commit_decoded_blob_tables(
        custom_names: &[&str],
        pool_entries: Vec<StagedBlobPoolEntry>,
        compounds: &[zenui_css_ir::selector::CompoundSelector],
    ) -> Result<CommittedBlobTables, super::sheet::SheetParseError> {
        let mut prop_guard = (!custom_names.is_empty()).then(PropInternerBatchGuard::lock);
        if let Some(ref guard) = prop_guard {
            guard
                .check_batch(custom_names.iter().copied())
                .map_err(|e| super::sheet::SheetParseError::Intern(e.into()))?;
        }

        let mut pool_guard = (!pool_entries.is_empty()).then(value_pool_write);
        if let Some(ref pool) = pool_guard {
            let mut new_keys = HashSet::new();
            for item in &pool_entries {
                if !pool.by_key.contains_key(&item.key) {
                    new_keys.insert(item.key.as_str());
                }
            }
            if pool
                .len
                .checked_add(new_keys.len())
                .is_none_or(|total| total > MAX_INTERNED_VALUES)
            {
                return Err(super::sheet::SheetParseError::Intern(
                    DeclInternError::ValueCapacity,
                ));
            }
        }

        let mut rel_guard =
            (!compounds.is_empty()).then(super::relation::RelationPoolBatchGuard::lock);
        if let Some(ref guard) = rel_guard {
            guard.check_batch(compounds)?;
        }

        let mut custom_ids = Vec::with_capacity(custom_names.len());
        if let Some(ref mut guard) = prop_guard {
            for &name in custom_names {
                custom_ids.push(guard.intern_infallible(name));
            }
        }
        let mut pool_ids = Vec::with_capacity(pool_entries.len());
        if let Some(ref mut pool) = pool_guard {
            for item in pool_entries {
                pool_ids.push(intern_pool_entry_infallible(pool, item.key, item.entry));
            }
        }
        let mut compound_ids = Vec::with_capacity(compounds.len());
        if let Some(ref mut guard) = rel_guard {
            for comp in compounds {
                compound_ids.push(guard.intern_infallible(comp.clone()));
            }
        }
        Ok((custom_ids, pool_ids, compound_ids))
    }

    /// 把 `zenui-css` 解析出的 [`ParsedDeclaration`] 转为紧凑 [`Decl`]。
    ///
    /// # Errors
    ///
    /// 属性未收录、驻留容量超限，或遇到非 `calc()` 数值上的 `NaN` / `±∞` 时返回 [`DeclInternError`]。
    #[cfg(all(test, feature = "runtime-css"))]
    pub(crate) fn try_from_parsed(decl: &ParsedDeclaration) -> Result<Self, DeclInternError> {
        let prepared = Self::prepare_from_parsed(decl)?;
        let (mut decls, _) = Self::commit_prepared_batch(vec![prepared], &[])?;
        Ok(decls
            .pop()
            .expect("single prepared declaration commits one decl"))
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
#[derive(Debug)]
enum PoolEntry {
    Css {
        value: CssValue,
        raw: Option<String>,
        has_var_or_attr: bool,
        direct_var: Option<(Box<str>, OnceLock<CustomPropId>)>,
    },
    Custom {
        value: CssValue,
        raw: String,
        author_raw: String,
        has_var_or_attr: bool,
    },
}

impl PoolEntry {
    fn css_value(&self) -> &CssValue {
        match self {
            Self::Css { value, .. } | Self::Custom { value, .. } => value,
        }
    }
}

pub(crate) use super::value_helpers::{
    css_value_contains_attr, css_value_contains_var, extract_custom_ident_excluding,
    extract_ident_text,
};

struct ValuePool {
    by_key: HashMap<String, u32>,
    len: usize,
}

const _: () = assert!(256 * 512 == MAX_INTERNED_VALUES);
static VALUE_SLAB: ChunkedSlab<PoolEntry, 256, 512> = ChunkedSlab::new();
static VALUE_POOL: OnceLock<RwLock<ValuePool>> = OnceLock::new();

/// 只读检查全局 `VALUE_POOL` 是否已驻留含指定子串的自定义属性值（并行安全，供零泄漏回归测试使用）。
#[doc(hidden)]
pub fn value_pool_contains_custom_raw(needle: &str) -> bool {
    VALUE_POOL.get().is_some_and(|pool| {
        let len = pool.read().unwrap_or_else(PoisonError::into_inner).len;
        (0..len).any(|idx| {
            VALUE_SLAB.get(idx).is_some_and(|entry| {
                matches!(
                    entry,
                    PoolEntry::Custom { raw, author_raw, .. }
                        if raw.contains(needle) || author_raw.contains(needle)
                )
            })
        })
    })
}

fn value_pool_lock() -> &'static RwLock<ValuePool> {
    VALUE_POOL.get_or_init(|| {
        RwLock::new(ValuePool {
            by_key: HashMap::new(),
            len: 0,
        })
    })
}

#[cfg(all(test, feature = "runtime-css"))]
fn value_pool_read() -> std::sync::RwLockReadGuard<'static, ValuePool> {
    value_pool_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

fn value_pool_write() -> RwLockWriteGuard<'static, ValuePool> {
    value_pool_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner)
}

#[cfg(feature = "runtime-css")]
#[derive(Clone, Copy, Debug)]
pub(crate) enum PoolValueTag {
    Ident,
    Var,
    Calc,
    Complex,
    CustomRaw,
}

#[cfg(feature = "runtime-css")]
impl PoolValueTag {
    pub(crate) const fn wrap(self, id: ValuePoolId) -> Value {
        match self {
            Self::Ident => Value::Ident(id),
            Self::Var => Value::Var(id),
            Self::Calc => Value::Calc(id),
            Self::Complex => Value::Complex(id),
            Self::CustomRaw => Value::CustomRaw(id),
        }
    }
}

/// 经 `blob_decode` Phase 1 预备完成的单个值池条目（尚未触碰全局锁）。
pub(crate) struct StagedBlobPoolEntry {
    key: String,
    entry: PoolEntry,
}

impl StagedBlobPoolEntry {
    pub(crate) fn prepare_css(
        value: CssValue,
        canon_raw: Option<&str>,
    ) -> Result<Self, DeclInternError> {
        if canon_raw.is_some_and(|r| r.len() > MAX_INTERNED_VALUE_BYTES) {
            return Err(DeclInternError::ValueCapacity);
        }
        let mut key = String::new();
        encode_css_value(&value, &mut key)?;
        if let Some(raw) = canon_raw {
            use std::fmt::Write;
            let projected_len = key
                .len()
                .saturating_add(7)
                .saturating_add(decimal_digits(raw.len()))
                .saturating_add(raw.len());
            if projected_len > MAX_ENCODED_KEY_BYTES {
                return Err(DeclInternError::ValueCapacity);
            }
            let _ = write!(key, "|VRAW:{}:{raw}", raw.len());
        }
        if key.len() > MAX_ENCODED_KEY_BYTES {
            return Err(DeclInternError::ValueCapacity);
        }
        let has_var_or_attr = css_value_contains_var(&value) || css_value_contains_attr(&value);
        let direct_var = match &value {
            CssValue::Var {
                name,
                fallback: None,
                fallback_raw: None,
            } if PropertyId::is_valid_custom_name(name)
                && name.len() <= super::property::MAX_INTERNED_NAME_BYTES
                && canon_raw.is_none_or(|r| !r.contains('\\')) =>
            {
                Some((name.clone().into_boxed_str(), OnceLock::new()))
            }
            _ => None,
        };
        Ok(Self {
            key,
            entry: PoolEntry::Css {
                value,
                raw: canon_raw.map(str::to_owned),
                has_var_or_attr,
                direct_var,
            },
        })
    }

    pub(crate) fn prepare_custom(
        value: CssValue,
        canonical_raw: &str,
        author_raw: &str,
    ) -> Result<Self, DeclInternError> {
        use std::fmt::Write;
        if canonical_raw.len() > MAX_INTERNED_VALUE_BYTES
            || author_raw.len() > MAX_INTERNED_VALUE_BYTES
        {
            return Err(DeclInternError::ValueCapacity);
        }
        let mut css_key = String::new();
        encode_css_value(&value, &mut css_key)?;
        let composite_len = 13usize
            .saturating_add(decimal_digits(canonical_raw.len()))
            .saturating_add(decimal_digits(author_raw.len()))
            .saturating_add(canonical_raw.len())
            .saturating_add(author_raw.len())
            .saturating_add(css_key.len());
        if composite_len > MAX_ENCODED_KEY_BYTES {
            return Err(DeclInternError::ValueCapacity);
        }
        let mut key = String::with_capacity(composite_len);
        let _ = write!(
            key,
            "RAW:{}:{canonical_raw}|AUTH:{}:{author_raw}|{css_key}",
            canonical_raw.len(),
            author_raw.len()
        );
        #[cfg(feature = "runtime-css")]
        let has_var_or_attr = css_value_contains_var(&value)
            || css_value_contains_attr(&value)
            || super::resolve_var::has_real_var_or_attr_token(author_raw)
            || super::resolve_var::has_real_var_or_attr_token(canonical_raw);
        #[cfg(not(feature = "runtime-css"))]
        let has_var_or_attr = css_value_contains_var(&value) || css_value_contains_attr(&value);
        Ok(Self {
            key,
            entry: PoolEntry::Custom {
                value,
                raw: canonical_raw.to_owned(),
                author_raw: author_raw.to_owned(),
                has_var_or_attr,
            },
        })
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn is_custom(&self) -> bool {
        matches!(self.entry, PoolEntry::Custom { .. })
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn encoded_key_len(&self) -> usize {
        self.key.len()
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn direct_var_bytes(&self) -> usize {
        match &self.entry {
            PoolEntry::Css {
                direct_var: Some((name, _)),
                ..
            } => name.len(),
            _ => 0,
        }
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn has_var_or_attr(&self) -> bool {
        match &self.entry {
            PoolEntry::Css {
                has_var_or_attr, ..
            }
            | PoolEntry::Custom {
                has_var_or_attr, ..
            } => *has_var_or_attr,
        }
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn css_value(&self) -> &CssValue {
        self.entry.css_value()
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn raw_var_text(&self) -> Option<&str> {
        match &self.entry {
            PoolEntry::Css { raw, .. } => raw.as_deref(),
            PoolEntry::Custom { raw, .. } => Some(raw.as_str()),
        }
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn author_raw_text(&self) -> Option<&str> {
        match &self.entry {
            PoolEntry::Css { .. } => None,
            PoolEntry::Custom { author_raw, .. } => Some(author_raw.as_str()),
        }
    }
}

#[cfg(feature = "runtime-css")]
#[derive(Debug)]
enum PreparedProp {
    Standard(StandardProperty),
    Custom(String),
}

#[cfg(feature = "runtime-css")]
#[derive(Debug)]
enum PreparedValue {
    Inline(Value),
    Pool {
        tag: PoolValueTag,
        key: String,
        entry: PoolEntry,
    },
}

#[cfg(feature = "runtime-css")]
#[derive(Debug)]
pub(crate) struct PreparedDecl {
    property: PreparedProp,
    value: PreparedValue,
    important: bool,
}

#[cfg(feature = "runtime-css")]
impl PreparedValue {
    fn pool_css(
        tag: PoolValueTag,
        css: &CssValue,
        raw_value: Option<&str>,
    ) -> Result<Self, DeclInternError> {
        let (key, canon_raw) = build_css_value_pool_key(css, raw_value)?;
        let has_var_or_attr = css_value_contains_var(css) || css_value_contains_attr(css);
        let direct_var = match css {
            CssValue::Var {
                name,
                fallback: None,
                fallback_raw: None,
            } if PropertyId::is_valid_custom_name(name)
                && name.len() <= super::property::MAX_INTERNED_NAME_BYTES
                && canon_raw.as_deref().is_none_or(|r| !r.contains('\\')) =>
            {
                Some((name.clone().into_boxed_str(), OnceLock::new()))
            }
            _ => None,
        };
        Ok(Self::Pool {
            tag,
            key,
            entry: PoolEntry::Css {
                value: css.clone(),
                raw: canon_raw,
                has_var_or_attr,
                direct_var,
            },
        })
    }

    fn prepare_for_prop(
        prop: StandardProperty,
        css: &CssValue,
        raw_value: Option<&str>,
    ) -> Result<Self, DeclInternError> {
        if raw_value
            .is_some_and(|raw| super::value_helpers::needs_raw_lexeme_preservation(prop, raw))
        {
            let tag = match css {
                CssValue::Var { .. } => PoolValueTag::Var,
                CssValue::Calc(_) => PoolValueTag::Calc,
                _ => PoolValueTag::Complex,
            };
            return Self::pool_css(tag, css, raw_value);
        }
        if is_color_only_property(prop) {
            match css {
                CssValue::Color(CssColor::Named { name, .. }) => {
                    if let Some(id) = NamedColorId::from_name(name) {
                        return Ok(Self::Inline(Value::Color(CompactColor::Named(id))));
                    }
                }
                CssValue::Color(CssColor::CurrentColor(_)) => {
                    return Ok(Self::Inline(Value::Color(CompactColor::CurrentColor)));
                }
                CssValue::Color(CssColor::System { color, raw })
                    if !color.is_deprecated_css_name(raw.as_deref()) =>
                {
                    return Ok(Self::Inline(Value::Color(CompactColor::System(
                        CascadeSystemColor::from_css(*color),
                    ))));
                }
                _ => {}
            }
        }
        Self::prepare_css_with_raw(css, raw_value)
    }

    fn prepare_css_with_raw(
        css: &CssValue,
        raw_value: Option<&str>,
    ) -> Result<Self, DeclInternError> {
        let raw_opt =
            raw_value.filter(|_| css_value_contains_var(css) || css_value_contains_attr(css));
        match css {
            CssValue::Var { .. } => Self::pool_css(PoolValueTag::Var, css, raw_opt),
            CssValue::Calc(_) => Self::pool_css(PoolValueTag::Calc, css, raw_opt),
            CssValue::Color(c)
                if raw_opt.is_some()
                    && !matches!(
                        c,
                        CssColor::Hex(_)
                            | CssColor::Named { .. }
                            | CssColor::CurrentColor(_)
                            | CssColor::System { .. }
                            | CssColor::WebkitLink { .. }
                    ) =>
            {
                Self::pool_css(PoolValueTag::Complex, css, raw_opt)
            }
            CssValue::Function { .. }
            | CssValue::ParenBlock(_)
            | CssValue::BracketBlock(_)
            | CssValue::RawTokens(_)
            | CssValue::List { .. } => Self::pool_css(PoolValueTag::Complex, css, raw_opt),
            _ => Self::prepare_css(css),
        }
    }

    fn prepare_css(css: &CssValue) -> Result<Self, DeclInternError> {
        match css {
            CssValue::Empty => Ok(Self::Inline(Value::Empty)),
            CssValue::Wide(kw) => Ok(Self::Inline(Value::Wide(CascadeWideKeyword::from_css(*kw)))),
            CssValue::Number(v) => {
                if !v.is_finite() {
                    return Err(DeclInternError::NonFiniteNumber);
                }
                if let Some(bits) = F32Bits::from_f64_exact(*v) {
                    Ok(Self::Inline(Value::Number(bits)))
                } else {
                    Self::pool_css(PoolValueTag::Complex, css, None)
                }
            }
            CssValue::Percentage(v) => {
                if !v.is_finite() {
                    return Err(DeclInternError::NonFiniteNumber);
                }
                if let Some(bits) = F32Bits::from_f64_exact(*v) {
                    Ok(Self::Inline(Value::Percentage(bits)))
                } else {
                    Self::pool_css(PoolValueTag::Complex, css, None)
                }
            }
            CssValue::Dimension { value, unit } => {
                if !value.is_finite() {
                    return Err(DeclInternError::NonFiniteNumber);
                }
                if let (Some(compact), Some(bits)) =
                    (CompactUnit::from_css(unit), F32Bits::from_f64_exact(*value))
                {
                    Ok(Self::Inline(Value::Dimension(bits, compact)))
                } else {
                    Self::pool_css(PoolValueTag::Complex, css, None)
                }
            }
            CssValue::Color(CssColor::Hex(rgba)) => {
                Ok(Self::Inline(Value::Color(CompactColor::Srgba(*rgba))))
            }
            CssValue::Color(CssColor::Named {
                name, raw: None, ..
            }) => {
                if let Some(id) = NamedColorId::from_name(name) {
                    Ok(Self::Inline(Value::Color(CompactColor::Named(id))))
                } else {
                    Self::pool_css(PoolValueTag::Complex, css, None)
                }
            }
            CssValue::Color(CssColor::CurrentColor(None)) => {
                Ok(Self::Inline(Value::Color(CompactColor::CurrentColor)))
            }
            CssValue::Color(CssColor::System { color, raw: None }) => Ok(Self::Inline(
                Value::Color(CompactColor::System(CascadeSystemColor::from_css(*color))),
            )),
            CssValue::Color(_) => Self::pool_css(PoolValueTag::Complex, css, None),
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
                    Ok(Self::Inline(Value::Ratio(n, d)))
                } else {
                    Self::pool_css(PoolValueTag::Complex, css, None)
                }
            }
            CssValue::Ident(_) => Self::pool_css(PoolValueTag::Ident, css, None),
            CssValue::Var { .. } => Self::pool_css(PoolValueTag::Var, css, None),
            CssValue::Calc(_) => Self::pool_css(PoolValueTag::Calc, css, None),
            CssValue::String(_)
            | CssValue::Function { .. }
            | CssValue::ParenBlock(_)
            | CssValue::BracketBlock(_)
            | CssValue::RawTokens(_)
            | CssValue::List { .. }
            | CssValue::Delim(_)
            | CssValue::Hash(_) => Self::pool_css(PoolValueTag::Complex, css, None),
        }
    }

    fn prepare_custom(css: &CssValue, raw_value: &str) -> Result<Self, DeclInternError> {
        if let CssValue::Wide(kw) = css {
            return Ok(Self::Inline(Value::Wide(CascadeWideKeyword::from_css(*kw))));
        }
        if let Some(kw) = parse_custom_css_wide_keyword(raw_value) {
            return Ok(Self::Inline(Value::Wide(kw)));
        }
        if matches!(css, CssValue::Empty) {
            return Ok(Self::Inline(Value::Empty));
        }
        let (key, canonical_raw, author_raw) = build_custom_value_pool_key(css, raw_value)?;
        let has_var_or_attr = css_value_contains_var(css)
            || css_value_contains_attr(css)
            || super::resolve_var::has_real_var_or_attr_token(&author_raw);
        Ok(Self::Pool {
            tag: PoolValueTag::CustomRaw,
            key,
            entry: PoolEntry::Custom {
                value: css.clone(),
                raw: canonical_raw,
                author_raw,
                has_var_or_attr,
            },
        })
    }

    #[cfg(all(test, feature = "runtime-css"))]
    fn commit_single(self) -> Result<Value, DeclInternError> {
        match self {
            Self::Inline(v) => Ok(v),
            Self::Pool { tag, key, entry } => {
                let mut pool = value_pool_write();
                if let Some(&id) = pool.by_key.get(&key) {
                    return Ok(tag.wrap(ValuePoolId(id)));
                }
                if pool.len >= MAX_INTERNED_VALUES {
                    return Err(DeclInternError::ValueCapacity);
                }
                Ok(tag.wrap(intern_pool_entry_infallible(&mut pool, key, entry)))
            }
        }
    }
}

fn intern_pool_entry_infallible(
    pool: &mut ValuePool,
    key: String,
    entry: PoolEntry,
) -> ValuePoolId {
    if let Some(&id) = pool.by_key.get(&key) {
        return ValuePoolId(id);
    }
    let id = pool.len as u32;
    VALUE_SLAB.set(id as usize, entry);
    pool.len += 1;
    pool.by_key.insert(key, id);
    ValuePoolId(id)
}

#[cfg(all(test, feature = "runtime-css"))]
pub(crate) fn value_pool_contains_decl(property: &str, raw_value: &str) -> bool {
    let parsed = parse_inline_style(&format!("{property}: {raw_value}"))
        .expect("probe declaration must parse");
    let [decl] = parsed.as_slice() else {
        panic!("expected single probe declaration");
    };
    let prepared = Decl::prepare_from_parsed(decl).expect("probe declaration must prepare");
    let PreparedValue::Pool { key, .. } = prepared.value else {
        panic!("probe declaration `{property}: {raw_value}` must encode to a pooled value");
    };
    value_pool_read().by_key.contains_key(&key)
}

#[cfg(all(test, feature = "runtime-css"))]
pub(crate) fn value_pool_contains_key_substring(needle: &str) -> bool {
    value_pool_read().by_key.keys().any(|k| k.contains(needle))
}

const fn decimal_digits(mut n: usize) -> usize {
    let mut digits = 1usize;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

#[cfg(feature = "runtime-css")]
fn build_css_value_pool_key(
    value: &CssValue,
    raw_value: Option<&str>,
) -> Result<(String, Option<String>), DeclInternError> {
    if raw_value.is_some_and(|r| r.len() > MAX_INTERNED_VALUE_BYTES) {
        return Err(DeclInternError::ValueCapacity);
    }
    let mut key = String::new();
    encode_css_value(value, &mut key)?;
    let canon_raw = raw_value.map(|r| canonicalize_raw_tokens(r).unwrap_or_else(|_| r.to_owned()));
    if canon_raw
        .as_ref()
        .is_some_and(|r| r.len() > MAX_INTERNED_VALUE_BYTES)
    {
        return Err(DeclInternError::ValueCapacity);
    }
    if let Some(ref raw) = canon_raw {
        use std::fmt::Write;
        let projected_len = key
            .len()
            .saturating_add(7)
            .saturating_add(decimal_digits(raw.len()))
            .saturating_add(raw.len());
        if projected_len > MAX_ENCODED_KEY_BYTES {
            return Err(DeclInternError::ValueCapacity);
        }
        let _ = write!(key, "|VRAW:{}:{raw}", raw.len());
    }
    if key.len() > MAX_ENCODED_KEY_BYTES {
        return Err(DeclInternError::ValueCapacity);
    }
    Ok((key, canon_raw))
}

#[cfg(feature = "runtime-css")]
fn build_custom_value_pool_key(
    value: &CssValue,
    raw_value: &str,
) -> Result<(String, String, String), DeclInternError> {
    use std::fmt::Write;
    if raw_value.len() > MAX_INTERNED_VALUE_BYTES {
        return Err(DeclInternError::ValueCapacity);
    }
    // 先编码 AST 校验非 `calc()` 数值的有限性，确保含非法非有限字面量的自定义属性与标准属性同样被拒绝且不污染驻留表。
    let mut css_key = String::new();
    encode_css_value(value, &mut css_key)?;
    let canonical_raw = canonicalize_raw_tokens(raw_value).unwrap_or_else(|_| raw_value.to_owned());
    let author_raw = preserve_custom_author_raw(raw_value);
    if canonical_raw.len() > MAX_INTERNED_VALUE_BYTES
        || author_raw.len() > MAX_INTERNED_VALUE_BYTES
        || css_key.len() > MAX_ENCODED_KEY_BYTES
    {
        return Err(DeclInternError::ValueCapacity);
    }
    // 组合键固定开销 `RAW::|AUTH::|` 共 13 字节，加上两段十进制长度与三段正文，须整体受 `MAX_ENCODED_KEY_BYTES` 约束。
    let composite_len = 13usize
        .saturating_add(decimal_digits(canonical_raw.len()))
        .saturating_add(decimal_digits(author_raw.len()))
        .saturating_add(canonical_raw.len())
        .saturating_add(author_raw.len())
        .saturating_add(css_key.len());
    if composite_len > MAX_ENCODED_KEY_BYTES {
        return Err(DeclInternError::ValueCapacity);
    }
    let mut key = String::with_capacity(composite_len);
    let _ = write!(
        key,
        "RAW:{}:{canonical_raw}|AUTH:{}:{author_raw}|{css_key}",
        canonical_raw.len(),
        author_raw.len()
    );
    if key.len() > MAX_ENCODED_KEY_BYTES {
        return Err(DeclInternError::ValueCapacity);
    }
    Ok((key, canonical_raw, author_raw))
}

/// 零副作用预检单条声明的确定性名称与驻留值字节/编码键上限，确保 `CapabilityMatrix::check_*`
/// 与 `CompiledSheet::parse_css` / `SheetBuilder::push_lowered_rule` 对超长输入判定一致。
#[cfg(feature = "runtime-css")]
pub(crate) fn check_decl_deterministic_intern_limits(
    property: &str,
    std_prop: Option<StandardProperty>,
    css: &CssValue,
    raw_value: &str,
) -> Result<(), &'static str> {
    let Some(prop) = std_prop else {
        if property.len() > super::property::MAX_INTERNED_NAME_BYTES {
            return Err("custom property name exceeds maximum byte length (1024 bytes)");
        }
        if raw_value.len() <= 512 {
            return Ok(());
        }
        return PreparedValue::prepare_custom(css, raw_value)
            .map(|_| ())
            .map_err(|_| {
                "CSS custom property value exceeds maximum byte or encoded-key budget (65536 bytes)"
            });
    };
    if raw_value.len() <= 512 {
        return Ok(());
    }
    PreparedValue::prepare_for_prop(prop, css, Some(raw_value))
        .map(|_| ())
        .map_err(
            |_| "CSS declaration value exceeds maximum byte or encoded-key budget (65536 bytes)",
        )
}

#[cfg(feature = "runtime-css")]
fn preserve_custom_author_raw(raw_value: &str) -> String {
    if raw_value.is_empty() {
        return String::new();
    }
    let clean = super::resolve_var::sanitize_css_nul(raw_value);
    let raw = clean.as_ref();
    let tokens = zenui_css_value_parse::lexer::tokenize_tolerant(raw);
    let trimmed = zenui_css_value_parse::lexer::trim_ws_tokens(&tokens);
    zenui_css_value_parse::lexer::normalize_token_slice(raw, trimmed)
}

/// 从已词法化的记号流判断自定义属性原文是否仅为单个 CSS 全局关键字记号（忽略首尾空白）。
#[cfg(feature = "runtime-css")]
pub(super) fn parse_custom_css_wide_keyword_tokens(
    tokens: &[zenui_css_value_parse::lexer::SpannedToken],
) -> Option<CascadeWideKeyword> {
    use zenui_css_value_parse::lexer::CssToken;
    let mut single: Option<&str> = None;
    for tok in tokens {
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

/// 当自定义属性原文仅包含单个 CSS 全局关键字记号（忽略首尾空白与注释）时识别为 [`CascadeWideKeyword`]。
#[cfg(feature = "runtime-css")]
pub(super) fn parse_custom_css_wide_keyword(raw: &str) -> Option<CascadeWideKeyword> {
    let tokens = zenui_css_value_parse::lexer::tokenize(raw).ok()?;
    parse_custom_css_wide_keyword_tokens(&tokens)
}
