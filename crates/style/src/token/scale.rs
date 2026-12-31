//! 间距、圆角、字号、字重、行高、边框宽度、滚动条宽度与断点 token。

use super::{TokenDescriptor, TokenId, UnknownToken};

/// 间距 token；名称是 `space.<步长>`，步长乘以 4 得到逻辑点。
///
/// 覆盖现有 class 的 0/1/2/3/4/6 步与更宽的组件间距；数值严格递增，
/// `space.0` 是唯一零值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpacingToken {
    /// `space.0`：0 点。
    Step0,
    /// `space.1`：4 点。
    Step1,
    /// `space.2`：8 点。
    Step2,
    /// `space.3`：12 点。
    Step3,
    /// `space.4`：16 点。
    Step4,
    /// `space.6`：24 点。
    Step6,
    /// `space.8`：32 点。
    Step8,
    /// `space.10`：40 点。
    Step10,
    /// `space.12`：48 点。
    Step12,
    /// `space.16`：64 点。
    Step16,
    /// `space.20`：80 点。
    Step20,
    /// `space.24`：96 点。
    Step24,
}

impl SpacingToken {
    /// 按 canonical 名称查找间距 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::Spacing(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::Spacing(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::Spacing)
    }
}

/// 圆角 token；名称是 `radius.<档位>`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RadiusToken {
    /// `radius.none`：直角。
    None,
    /// `radius.sm`：6 点。
    Small,
    /// `radius.md`：8 点。
    Medium,
    /// `radius.lg`：10 点。
    Large,
    /// `radius.xl`：14 点。
    XLarge,
    /// `radius.2xl`：18 点。
    TwoXLarge,
    /// `radius.3xl`：22 点。
    ThreeXLarge,
    /// `radius.4xl`：26 点。
    FourXLarge,
    /// `radius.full`：胶囊圆角，由渲染取较短边的一半。
    Full,
}

impl RadiusToken {
    /// 按 canonical 名称查找圆角 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::Radius(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::Radius(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::Radius)
    }
}

/// 圆角值：固定逻辑点或胶囊。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RadiusValue {
    /// 固定逻辑点。
    Points(i32),
    /// 胶囊圆角；渲染器取较短边的一半。
    Full,
}

/// 字号 token；名称是 `font.size.<档位>`，值以逻辑点表示。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontSizeToken {
    /// `font.size.xs`：11 点。
    XSmall,
    /// `font.size.sm`：12 点。
    Small,
    /// `font.size.base`：14 点。
    Base,
    /// `font.size.lg`：16 点。
    Large,
    /// `font.size.xl`：20 点。
    XLarge,
    /// `font.size.2xl`：24 点。
    XXLarge,
}

impl FontSizeToken {
    /// 按 canonical 名称查找字号 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::FontSize(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::FontSize(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::FontSize)
    }
}

/// 字重 token；名称是 `font.weight.<档位>`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontWeightToken {
    /// `font.weight.normal`：400。
    Normal,
    /// `font.weight.medium`：500。
    Medium,
    /// `font.weight.semibold`：600。
    Semibold,
    /// `font.weight.bold`：700。
    Bold,
}

impl FontWeightToken {
    /// 按 canonical 名称查找字重 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::FontWeight(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::FontWeight(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::FontWeight)
    }
}

/// 行高 token；名称是 `font.line-height.<档位>`，值是相对字号的倍数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineHeightToken {
    /// `font.line-height.tight`：1.25。
    Tight,
    /// `font.line-height.normal`：1.5。
    Normal,
    /// `font.line-height.relaxed`：1.75。
    Relaxed,
    /// `font.line-height.loose`：2.0。
    Loose,
}

impl LineHeightToken {
    /// 按 canonical 名称查找行高 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::LineHeight(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::LineHeight(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::LineHeight)
    }
}

/// 字距 token；名称是 `font.letter-spacing.<档位>`，值相对字号以 1/64 em 表示。
///
/// `tight` 收紧、`wide` 放宽，刻度关于 `normal` 对称。值的最终逻辑点由
/// [`crate::LetterSpacing::resolve`] 按元素字号换算。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LetterSpacingToken {
    /// `font.letter-spacing.tight`：-2/64 em。
    Tight,
    /// `font.letter-spacing.normal`：0。
    Normal,
    /// `font.letter-spacing.wide`：2/64 em。
    Wide,
}

impl LetterSpacingToken {
    /// 按 canonical 名称查找字距 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::LetterSpacing(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::LetterSpacing(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::LetterSpacing)
    }
}

/// 行高倍数；以 1/64 定点存储，快照不出现 `f32`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineHeight(i32);

impl LineHeight {
    /// 用 1/64 定点倍数构造；64 表示 1.0。
    pub const fn from_fixed(value: i32) -> Self {
        Self(value)
    }

    /// 1/64 定点倍数。
    pub const fn fixed(self) -> i32 {
        self.0
    }

    /// 按字号（逻辑点）换算行高；乘法在 `i64` 中进行，结果截断为整数点。
    pub const fn resolve(self, font_size: i32) -> i32 {
        ((font_size as i64 * self.0 as i64) / 64) as i32
    }
}

/// 边框宽度 token；名称是 `border-width.<档位>`，值以逻辑点表示。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BorderWidthToken {
    /// `border-width.none`：0 点。
    None,
    /// `border-width.thin`：1 点。
    Thin,
    /// `border-width.thick`：2 点。
    Thick,
}

impl BorderWidthToken {
    /// 按 canonical 名称查找边框宽度 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::BorderWidth(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::BorderWidth(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::BorderWidth)
    }
}

/// 覆盖式滚动条宽度 token；名称是 `scrollbar.width.<档位>`，值以逻辑点表示。
///
/// `None` 隐藏滚动条但保留滚轮、键盘与 UIA 滚动；它不改变容器的可滚动性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollbarWidthToken {
    /// `scrollbar.width.none`：0 点，不绘制滚动条。
    None,
    /// `scrollbar.width.thin`：4 点。
    Thin,
    /// `scrollbar.width.default`：8 点。
    Default,
}

/// 视口与容器尺寸条件的断点 token；名称是 `breakpoint.<档位>`。
///
/// 阈值是逻辑点，按“最小尺寸”解释：视口或容器在查询轴上大于等于阈值时
/// 条件成立。主题可以覆盖单个阈值，场景按当前主题解析；class 词表只暴露
/// `sm`、`md`、`lg`、`xl` 四个档位，不接受自定义数值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BreakpointToken {
    /// `breakpoint.sm`：640 点。
    Small,
    /// `breakpoint.md`：768 点。
    Medium,
    /// `breakpoint.lg`：1024 点。
    Large,
    /// `breakpoint.xl`：1280 点。
    XLarge,
    /// `breakpoint.3xl`：1600 点。
    ThreeXLarge,
    /// `breakpoint.4xl`：2000 点。
    FourXLarge,
}

impl BreakpointToken {
    /// 按 canonical 名称查找断点 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::Breakpoint(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::Breakpoint(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::Breakpoint)
    }
}

impl ScrollbarWidthToken {
    /// 按 canonical 名称查找滚动条宽度 token。
    ///
    /// # Errors
    ///
    /// 名称未登记或属于其它类别时返回 [`UnknownToken`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        match TokenId::from_name(name)? {
            TokenId::ScrollbarWidth(token) => Ok(token),
            _ => Err(UnknownToken::new(name)),
        }
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在登记表中恰有一条记录；缺登记是 crate 内部错误。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TokenId::ScrollbarWidth(self).descriptor()
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 本类别的全部登记项，按登记顺序。
    pub fn tokens() -> impl Iterator<Item = &'static TokenDescriptor> {
        super::category_tokens(super::TokenKind::ScrollbarWidth)
    }
}

/// 间距密度基准单位（用于主题 `--spacing` 变量，严格无 `f32` 以维持 `Eq + Hash`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpacingLengthUnit {
    /// 相对根字号的 `rem` 单位（随系统 `text_scale` 等比缩放）。
    Rem,
    /// 固定逻辑像素 `px` 单位。
    Px,
}

/// 1/64 定点表示的 `--spacing` 步进基准（无 `f32`，保持 `Copy + Eq + Hash`）。
///
/// Tailwind v4 的间距工具类（如 `p-4`、`gap-2`、`h-8`）全部展开为 `calc(var(--spacing) * N)`：
/// - 默认 Nova / Lyra：`SpacingUnit::rem_q64(16)`（`0.25rem`，16px 根字号下为 `4px`）；
/// - 紧凑 Mira：`SpacingUnit::rem_q64(14)`（`0.21875rem`，16px 根字号下为 `3.5px`）；
/// - 舒展 Vega / Maia：`SpacingUnit::rem_q64(18)`（`0.28125rem`，16px 根字号下为 `4.5px`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpacingUnit {
    unit: SpacingLengthUnit,
    q64: u16,
}

impl SpacingUnit {
    /// 以 1/64 `rem` 定点步进构造间距基准（如 `16` 表示 `0.25rem`）。
    #[must_use]
    pub const fn rem_q64(q64: u16) -> Self {
        Self {
            unit: SpacingLengthUnit::Rem,
            q64,
        }
    }

    /// 以 1/64 `px` 定点步进构造间距基准（如 `256` 表示 `4px`）。
    #[must_use]
    pub const fn px_q64(q64: u16) -> Self {
        Self {
            unit: SpacingLengthUnit::Px,
            q64,
        }
    }

    /// 标准 Tailwind v4 默认间距基准（`0.25rem` = `16/64 rem`）。
    #[must_use]
    pub const fn default_rem() -> Self {
        Self::rem_q64(16)
    }

    /// 长度单位（`rem` 或 `px`）。
    #[must_use]
    pub const fn unit(self) -> SpacingLengthUnit {
        self.unit
    }

    /// 1/64 定点原始计数。
    #[must_use]
    pub const fn q64(self) -> u16 {
        self.q64
    }

    /// 序列化为无损标准 CSS 长度值（如 `"0.25rem"`、`"0.21875rem"`、`"4px"`）。
    #[must_use]
    pub fn to_css_value(self) -> String {
        let val = f64::from(self.q64) / 64.0;
        match self.unit {
            SpacingLengthUnit::Rem => format!("{val}rem"),
            SpacingLengthUnit::Px => format!("{val}px"),
        }
    }
}

impl Default for SpacingUnit {
    fn default() -> Self {
        Self::default_rem()
    }
}
