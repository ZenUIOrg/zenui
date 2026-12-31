//! 设计 token 登记：类别、canonical 名称与基础值。
//!
//! 每个 token 是封闭枚举里的一个值，并且在 [`TOKENS`] 里恰有一条登记。
//! [`TokenId::from_name`] 按 canonical 名称在全量登记中查找；类别枚举（如
//! [`ColorToken`]）提供同类别的类型化查找与迭代。查找区分大小写，未知名称返回
//! [`UnknownToken`]，不回退到默认 token 或默认值。
//!
//! 登记项带一个基础值：间距、圆角、字体、边框、滚动条宽度、断点、阴影、动效、
//! z 层级、不透明度与绘制变换在 light/dark/高对比度之间相同，颜色的基础值是
//! 浅色外观。主题按模式覆盖颜色，值由 [`Theme`](crate::theme::Theme) 解析；
//! 本模块不保存运行时状态。
//!
//! class 解析把间距、圆角、字体、行高、边框宽度、不透明度、绘制变换与颜色
//! utility 发射为本模块的 [`TokenId`] 引用，尺寸条件把断点名称发射为断点
//! token，场景按主题解析。渲染调色板尚未读取登记。
//!
//! ```
//! use zenui_style::token::{ColorToken, SpacingToken, TokenId};
//!
//! assert_eq!(
//!     TokenId::from_name("color.primary"),
//!     Ok(TokenId::Color(ColorToken::Primary))
//! );
//! assert_eq!(SpacingToken::Step4.name(), "space.4");
//! assert!(TokenId::from_name("color.missing").is_err());
//! ```

mod color;
mod effects;
mod paint;
mod scale;

use std::fmt;

pub use color::ColorToken;
pub use effects::{
    CubicBezier, MotionDurationToken, MotionEasingToken, ShadowToken, ShadowValue, ZLayerToken,
};
pub use paint::{OpacityToken, TransformToken};
pub use scale::{
    BorderWidthToken, BreakpointToken, FontSizeToken, FontWeightToken, LetterSpacingToken,
    LineHeight, LineHeightToken, RadiusToken, RadiusValue, ScrollbarWidthToken, SpacingLengthUnit,
    SpacingToken, SpacingUnit,
};

use crate::{LetterSpacing, PaintTransform};

/// 一个 token 的类别；类别决定主题值的形状。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// 颜色。
    Color,
    /// 间距。
    Spacing,
    /// 圆角。
    Radius,
    /// 字号。
    FontSize,
    /// 字重。
    FontWeight,
    /// 行高。
    LineHeight,
    /// 字距。
    LetterSpacing,
    /// 边框宽度。
    BorderWidth,
    /// 阴影。
    Shadow,
    /// 动效时长。
    MotionDuration,
    /// 动效曲线。
    MotionEasing,
    /// 层叠层级。
    ZLayer,
    /// 覆盖式滚动条宽度。
    ScrollbarWidth,
    /// 尺寸条件断点。
    Breakpoint,
    /// 元素自身绘制的不透明度。
    Opacity,
    /// 绘制变换。
    Transform,
}

impl fmt::Display for TokenKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Color => "color",
            Self::Spacing => "spacing",
            Self::Radius => "radius",
            Self::FontSize => "font-size",
            Self::FontWeight => "font-weight",
            Self::LineHeight => "line-height",
            Self::LetterSpacing => "letter-spacing",
            Self::BorderWidth => "border-width",
            Self::Shadow => "shadow",
            Self::MotionDuration => "motion-duration",
            Self::MotionEasing => "motion-easing",
            Self::ZLayer => "z-layer",
            Self::ScrollbarWidth => "scrollbar-width",
            Self::Breakpoint => "breakpoint",
            Self::Opacity => "opacity",
            Self::Transform => "transform",
        };
        formatter.write_str(name)
    }
}

/// 一个设计 token 的身份。
///
/// 变体与类别枚举一一对应；[`TokenId::from_name`] 是跨类别的全量入口，
/// 类别枚举的 `from_name` 只接受本类别的名称。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenId {
    /// 颜色 token。
    Color(ColorToken),
    /// 间距 token。
    Spacing(SpacingToken),
    /// 圆角 token。
    Radius(RadiusToken),
    /// 字号 token。
    FontSize(FontSizeToken),
    /// 字重 token。
    FontWeight(FontWeightToken),
    /// 行高 token。
    LineHeight(LineHeightToken),
    /// 字距 token。
    LetterSpacing(LetterSpacingToken),
    /// 边框宽度 token。
    BorderWidth(BorderWidthToken),
    /// 阴影 token。
    Shadow(ShadowToken),
    /// 动效时长 token。
    MotionDuration(MotionDurationToken),
    /// 动效曲线 token。
    MotionEasing(MotionEasingToken),
    /// 层叠层级 token。
    ZLayer(ZLayerToken),
    /// 覆盖式滚动条宽度 token。
    ScrollbarWidth(ScrollbarWidthToken),
    /// 尺寸条件断点 token。
    Breakpoint(BreakpointToken),
    /// 不透明度 token。
    Opacity(OpacityToken),
    /// 绘制变换 token。
    Transform(TransformToken),
}

impl TokenId {
    /// 按 canonical 名称查找 token；区分大小写。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownToken`]，保留调用方给出的原文。
    pub fn from_name(name: &str) -> Result<Self, UnknownToken> {
        TOKENS
            .iter()
            .find(|descriptor| descriptor.name == name)
            .map(|descriptor| descriptor.id)
            .ok_or_else(|| UnknownToken::new(name))
    }

    /// 这个 token 的登记项。
    ///
    /// 每个 variant 在 [`TOKENS`] 中恰有一条登记；缺登记是 crate 内部错误，
    /// 由本模块的单元测试覆盖。
    pub fn descriptor(self) -> &'static TokenDescriptor {
        TOKENS
            .iter()
            .find(|descriptor| descriptor.id == self)
            .expect("every token variant has exactly one TOKENS entry")
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 这个 token 的类别。
    pub const fn kind(self) -> TokenKind {
        match self {
            Self::Color(_) => TokenKind::Color,
            Self::Spacing(_) => TokenKind::Spacing,
            Self::Radius(_) => TokenKind::Radius,
            Self::FontSize(_) => TokenKind::FontSize,
            Self::FontWeight(_) => TokenKind::FontWeight,
            Self::LineHeight(_) => TokenKind::LineHeight,
            Self::LetterSpacing(_) => TokenKind::LetterSpacing,
            Self::BorderWidth(_) => TokenKind::BorderWidth,
            Self::Shadow(_) => TokenKind::Shadow,
            Self::MotionDuration(_) => TokenKind::MotionDuration,
            Self::MotionEasing(_) => TokenKind::MotionEasing,
            Self::ZLayer(_) => TokenKind::ZLayer,
            Self::ScrollbarWidth(_) => TokenKind::ScrollbarWidth,
            Self::Breakpoint(_) => TokenKind::Breakpoint,
            Self::Opacity(_) => TokenKind::Opacity,
            Self::Transform(_) => TokenKind::Transform,
        }
    }

    /// 按登记顺序迭代全部 token。
    pub fn all() -> impl Iterator<Item = Self> {
        TOKENS.iter().map(|descriptor| descriptor.id)
    }

    /// token 在 [`TOKENS`] 中的位置；只供 crate 内的固定容量存储使用。
    pub(crate) fn index(self) -> usize {
        TOKENS
            .iter()
            .position(|descriptor| descriptor.id == self)
            .expect("every token variant has exactly one TOKENS entry")
    }
}

/// 一条 token 登记：身份、canonical 名称与基础值。
///
/// 名称与身份一一对应；基础值仅供内建主题构造，不是公共解析入口。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenDescriptor {
    id: TokenId,
    name: &'static str,
    base: TokenValue,
}

impl TokenDescriptor {
    const fn new(id: TokenId, name: &'static str, base: TokenValue) -> Self {
        Self { id, name, base }
    }

    /// 这条登记对应的 token。
    pub const fn id(self) -> TokenId {
        self.id
    }

    /// canonical 名称。
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// 内建主题的起点值；颜色之外的主题共用它。
    pub(crate) const fn base(self) -> TokenValue {
        self.base
    }
}

/// 一个 token 的类型化值。
///
/// 每个类别有独立的变体，主题写入时按类别校验；不含 `f32`，长度以逻辑点或
/// 1/64 定点整数表示，快照可以安全携带。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenValue {
    /// 颜色的 RGBA 字节。
    Color([u8; 4]),
    /// 间距的逻辑点值。
    Spacing(i32),
    /// 圆角值。
    Radius(RadiusValue),
    /// 字号的逻辑点值。
    FontSize(i32),
    /// 字重。
    FontWeight(u16),
    /// 行高倍数。
    LineHeight(LineHeight),
    /// 字距；1/64 em 定点值。
    LetterSpacing(LetterSpacing),
    /// 边框宽度的逻辑点值。
    BorderWidth(i32),
    /// 阴影的偏移、模糊、扩散与颜色来源。
    Shadow(ShadowValue),
    /// 动效时长的毫秒数。
    MotionDuration(u16),
    /// 动效曲线。
    MotionEasing(CubicBezier),
    /// 层叠层级。
    ZLayer(i16),
    /// 覆盖式滚动条宽度的逻辑点值；`0` 隐藏滚动条。
    ScrollbarWidth(i32),
    /// 尺寸条件的断点阈值（逻辑点，最小尺寸）。
    Breakpoint(i32),
    /// 元素自身绘制的不透明度百分比（0–100）。
    Opacity(u8),
    /// 绘制变换的定点分量。
    Transform(PaintTransform),
}

impl TokenValue {
    /// 这个值形状对应的类别；主题写入时与 [`TokenId::kind`] 比较。
    pub const fn kind(self) -> TokenKind {
        match self {
            Self::Color(_) => TokenKind::Color,
            Self::Spacing(_) => TokenKind::Spacing,
            Self::Radius(_) => TokenKind::Radius,
            Self::FontSize(_) => TokenKind::FontSize,
            Self::FontWeight(_) => TokenKind::FontWeight,
            Self::LineHeight(_) => TokenKind::LineHeight,
            Self::LetterSpacing(_) => TokenKind::LetterSpacing,
            Self::BorderWidth(_) => TokenKind::BorderWidth,
            Self::Shadow(_) => TokenKind::Shadow,
            Self::MotionDuration(_) => TokenKind::MotionDuration,
            Self::MotionEasing(_) => TokenKind::MotionEasing,
            Self::ZLayer(_) => TokenKind::ZLayer,
            Self::ScrollbarWidth(_) => TokenKind::ScrollbarWidth,
            Self::Breakpoint(_) => TokenKind::Breakpoint,
            Self::Opacity(_) => TokenKind::Opacity,
            Self::Transform(_) => TokenKind::Transform,
        }
    }
}

/// 在登记中找不到 token 名称。
///
/// 错误保留调用方给出的原文；查找不会回退到默认 token 或默认值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownToken {
    name: String,
}

impl UnknownToken {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
        }
    }

    /// 调用方给出的名称原文。
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for UnknownToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown token `{}`", self.name)
    }
}

impl std::error::Error for UnknownToken {}

/// 全部 token 登记，按类别与类型化取值顺序排列。
///
/// 顺序是主题固定容量存储的下标；测试固定了每个 variant 恰有一条登记、
/// 名称唯一且往返成立。
pub const TOKENS: &[TokenDescriptor] = &[
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Background),
        "color.background",
        TokenValue::Color([255, 255, 255, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Surface),
        "color.surface",
        TokenValue::Color([248, 248, 248, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Foreground),
        "color.foreground",
        TokenValue::Color([10, 10, 10, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Muted),
        "color.muted",
        TokenValue::Color([245, 245, 245, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::MutedHover),
        "color.muted-hover",
        TokenValue::Color([235, 235, 235, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::MutedPressed),
        "color.muted-pressed",
        TokenValue::Color([222, 222, 222, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::MutedForeground),
        "color.muted-foreground",
        TokenValue::Color([115, 115, 115, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::DisabledForeground),
        "color.disabled-foreground",
        TokenValue::Color([185, 185, 185, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Border),
        "color.border",
        TokenValue::Color([229, 229, 229, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Input),
        "color.input",
        TokenValue::Color([229, 229, 229, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Primary),
        "color.primary",
        TokenValue::Color([23, 23, 23, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::PrimaryHover),
        "color.primary-hover",
        TokenValue::Color([69, 69, 69, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::PrimaryPressed),
        "color.primary-pressed",
        TokenValue::Color([93, 93, 93, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::PrimaryForeground),
        "color.primary-foreground",
        TokenValue::Color([250, 250, 250, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Destructive),
        "color.destructive",
        TokenValue::Color([228, 0, 22, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::DestructiveHover),
        "color.destructive-hover",
        TokenValue::Color([233, 51, 69, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::DestructiveForeground),
        "color.destructive-foreground",
        TokenValue::Color([252, 243, 243, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Ring),
        "color.ring",
        TokenValue::Color([161, 161, 161, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::RingBorder),
        "color.ring-border",
        TokenValue::Color([208, 208, 208, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Overlay),
        "color.overlay",
        TokenValue::Color([0, 0, 0, 128]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Shadow),
        "color.shadow",
        TokenValue::Color([0, 0, 0, 64]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Success),
        "color.success",
        TokenValue::Color([22, 163, 74, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Warning),
        "color.warning",
        TokenValue::Color([217, 119, 6, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Info),
        "color.info",
        TokenValue::Color([8, 145, 178, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Card),
        "color.card",
        TokenValue::Color([255, 255, 255, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::CardForeground),
        "color.card-foreground",
        TokenValue::Color([10, 10, 10, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Popover),
        "color.popover",
        TokenValue::Color([255, 255, 255, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::PopoverForeground),
        "color.popover-foreground",
        TokenValue::Color([10, 10, 10, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Secondary),
        "color.secondary",
        TokenValue::Color([245, 245, 245, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SecondaryForeground),
        "color.secondary-foreground",
        TokenValue::Color([23, 23, 23, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Accent),
        "color.accent",
        TokenValue::Color([245, 245, 245, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::AccentForeground),
        "color.accent-foreground",
        TokenValue::Color([23, 23, 23, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Chart1),
        "color.chart-1",
        TokenValue::Color([145, 197, 255, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Chart2),
        "color.chart-2",
        TokenValue::Color([50, 128, 255, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Chart3),
        "color.chart-3",
        TokenValue::Color([21, 93, 252, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Chart4),
        "color.chart-4",
        TokenValue::Color([20, 71, 230, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Chart5),
        "color.chart-5",
        TokenValue::Color([25, 60, 184, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Sidebar),
        "color.sidebar",
        TokenValue::Color([250, 250, 250, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SidebarForeground),
        "color.sidebar-foreground",
        TokenValue::Color([10, 10, 10, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SidebarPrimary),
        "color.sidebar-primary",
        TokenValue::Color([23, 23, 23, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SidebarPrimaryForeground),
        "color.sidebar-primary-foreground",
        TokenValue::Color([250, 250, 250, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SidebarAccent),
        "color.sidebar-accent",
        TokenValue::Color([245, 245, 245, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SidebarAccentForeground),
        "color.sidebar-accent-foreground",
        TokenValue::Color([23, 23, 23, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SidebarBorder),
        "color.sidebar-border",
        TokenValue::Color([229, 229, 229, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SidebarRing),
        "color.sidebar-ring",
        TokenValue::Color([161, 161, 161, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SurfaceForeground),
        "color.surface-foreground",
        TokenValue::Color([10, 10, 10, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Code),
        "color.code",
        TokenValue::Color([248, 248, 248, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::CodeForeground),
        "color.code-foreground",
        TokenValue::Color([10, 10, 10, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::CodeHighlight),
        "color.code-highlight",
        TokenValue::Color([242, 242, 242, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::CodeNumber),
        "color.code-number",
        TokenValue::Color([116, 116, 116, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::Selection),
        "color.selection",
        TokenValue::Color([23, 23, 23, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Color(ColorToken::SelectionForeground),
        "color.selection-foreground",
        TokenValue::Color([255, 255, 255, 255]),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step0),
        "space.0",
        TokenValue::Spacing(0),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step1),
        "space.1",
        TokenValue::Spacing(4),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step2),
        "space.2",
        TokenValue::Spacing(8),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step3),
        "space.3",
        TokenValue::Spacing(12),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step4),
        "space.4",
        TokenValue::Spacing(16),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step6),
        "space.6",
        TokenValue::Spacing(24),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step8),
        "space.8",
        TokenValue::Spacing(32),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step10),
        "space.10",
        TokenValue::Spacing(40),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step12),
        "space.12",
        TokenValue::Spacing(48),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step16),
        "space.16",
        TokenValue::Spacing(64),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step20),
        "space.20",
        TokenValue::Spacing(80),
    ),
    TokenDescriptor::new(
        TokenId::Spacing(SpacingToken::Step24),
        "space.24",
        TokenValue::Spacing(96),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::None),
        "radius.none",
        TokenValue::Radius(RadiusValue::Points(0)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::Small),
        "radius.sm",
        TokenValue::Radius(RadiusValue::Points(6)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::Medium),
        "radius.md",
        TokenValue::Radius(RadiusValue::Points(8)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::Large),
        "radius.lg",
        TokenValue::Radius(RadiusValue::Points(10)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::XLarge),
        "radius.xl",
        TokenValue::Radius(RadiusValue::Points(14)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::TwoXLarge),
        "radius.2xl",
        TokenValue::Radius(RadiusValue::Points(18)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::ThreeXLarge),
        "radius.3xl",
        TokenValue::Radius(RadiusValue::Points(22)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::FourXLarge),
        "radius.4xl",
        TokenValue::Radius(RadiusValue::Points(26)),
    ),
    TokenDescriptor::new(
        TokenId::Radius(RadiusToken::Full),
        "radius.full",
        TokenValue::Radius(RadiusValue::Full),
    ),
    TokenDescriptor::new(
        TokenId::FontSize(FontSizeToken::XSmall),
        "font.size.xs",
        TokenValue::FontSize(11),
    ),
    TokenDescriptor::new(
        TokenId::FontSize(FontSizeToken::Small),
        "font.size.sm",
        TokenValue::FontSize(12),
    ),
    TokenDescriptor::new(
        TokenId::FontSize(FontSizeToken::Base),
        "font.size.base",
        TokenValue::FontSize(14),
    ),
    TokenDescriptor::new(
        TokenId::FontSize(FontSizeToken::Large),
        "font.size.lg",
        TokenValue::FontSize(16),
    ),
    TokenDescriptor::new(
        TokenId::FontSize(FontSizeToken::XLarge),
        "font.size.xl",
        TokenValue::FontSize(20),
    ),
    TokenDescriptor::new(
        TokenId::FontSize(FontSizeToken::XXLarge),
        "font.size.2xl",
        TokenValue::FontSize(24),
    ),
    TokenDescriptor::new(
        TokenId::FontWeight(FontWeightToken::Normal),
        "font.weight.normal",
        TokenValue::FontWeight(400),
    ),
    TokenDescriptor::new(
        TokenId::FontWeight(FontWeightToken::Medium),
        "font.weight.medium",
        TokenValue::FontWeight(500),
    ),
    TokenDescriptor::new(
        TokenId::FontWeight(FontWeightToken::Semibold),
        "font.weight.semibold",
        TokenValue::FontWeight(600),
    ),
    TokenDescriptor::new(
        TokenId::FontWeight(FontWeightToken::Bold),
        "font.weight.bold",
        TokenValue::FontWeight(700),
    ),
    TokenDescriptor::new(
        TokenId::LineHeight(LineHeightToken::Tight),
        "font.line-height.tight",
        TokenValue::LineHeight(LineHeight::from_fixed(80)),
    ),
    TokenDescriptor::new(
        TokenId::LineHeight(LineHeightToken::Normal),
        "font.line-height.normal",
        TokenValue::LineHeight(LineHeight::from_fixed(96)),
    ),
    TokenDescriptor::new(
        TokenId::LineHeight(LineHeightToken::Relaxed),
        "font.line-height.relaxed",
        TokenValue::LineHeight(LineHeight::from_fixed(112)),
    ),
    TokenDescriptor::new(
        TokenId::LineHeight(LineHeightToken::Loose),
        "font.line-height.loose",
        TokenValue::LineHeight(LineHeight::from_fixed(128)),
    ),
    TokenDescriptor::new(
        TokenId::LetterSpacing(LetterSpacingToken::Tight),
        "font.letter-spacing.tight",
        TokenValue::LetterSpacing(LetterSpacing::from_fixed(-2)),
    ),
    TokenDescriptor::new(
        TokenId::LetterSpacing(LetterSpacingToken::Normal),
        "font.letter-spacing.normal",
        TokenValue::LetterSpacing(LetterSpacing::from_fixed(0)),
    ),
    TokenDescriptor::new(
        TokenId::LetterSpacing(LetterSpacingToken::Wide),
        "font.letter-spacing.wide",
        TokenValue::LetterSpacing(LetterSpacing::from_fixed(2)),
    ),
    TokenDescriptor::new(
        TokenId::BorderWidth(BorderWidthToken::None),
        "border-width.none",
        TokenValue::BorderWidth(0),
    ),
    TokenDescriptor::new(
        TokenId::BorderWidth(BorderWidthToken::Thin),
        "border-width.thin",
        TokenValue::BorderWidth(1),
    ),
    TokenDescriptor::new(
        TokenId::BorderWidth(BorderWidthToken::Thick),
        "border-width.thick",
        TokenValue::BorderWidth(2),
    ),
    TokenDescriptor::new(
        TokenId::Shadow(ShadowToken::None),
        "shadow.none",
        TokenValue::Shadow(ShadowValue::new(0, 0, 0, 0, ColorToken::Shadow)),
    ),
    TokenDescriptor::new(
        TokenId::Shadow(ShadowToken::Small),
        "shadow.sm",
        TokenValue::Shadow(ShadowValue::new(0, 1, 2, 0, ColorToken::Shadow)),
    ),
    TokenDescriptor::new(
        TokenId::Shadow(ShadowToken::Medium),
        "shadow.md",
        TokenValue::Shadow(ShadowValue::new(0, 2, 4, 0, ColorToken::Shadow)),
    ),
    TokenDescriptor::new(
        TokenId::Shadow(ShadowToken::Large),
        "shadow.lg",
        TokenValue::Shadow(ShadowValue::new(0, 4, 8, 0, ColorToken::Shadow)),
    ),
    TokenDescriptor::new(
        TokenId::MotionDuration(MotionDurationToken::Instant),
        "motion.duration.instant",
        TokenValue::MotionDuration(0),
    ),
    TokenDescriptor::new(
        TokenId::MotionDuration(MotionDurationToken::Fast),
        "motion.duration.fast",
        TokenValue::MotionDuration(100),
    ),
    TokenDescriptor::new(
        TokenId::MotionDuration(MotionDurationToken::Normal),
        "motion.duration.normal",
        TokenValue::MotionDuration(200),
    ),
    TokenDescriptor::new(
        TokenId::MotionDuration(MotionDurationToken::Slow),
        "motion.duration.slow",
        TokenValue::MotionDuration(300),
    ),
    TokenDescriptor::new(
        TokenId::MotionEasing(MotionEasingToken::Standard),
        "motion.easing.standard",
        TokenValue::MotionEasing(CubicBezier::new(400, 0, 200, 1000)),
    ),
    TokenDescriptor::new(
        TokenId::MotionEasing(MotionEasingToken::Decelerate),
        "motion.easing.decelerate",
        TokenValue::MotionEasing(CubicBezier::new(0, 0, 200, 1000)),
    ),
    TokenDescriptor::new(
        TokenId::MotionEasing(MotionEasingToken::Accelerate),
        "motion.easing.accelerate",
        TokenValue::MotionEasing(CubicBezier::new(400, 0, 1000, 1000)),
    ),
    TokenDescriptor::new(
        TokenId::ZLayer(ZLayerToken::Base),
        "z.base",
        TokenValue::ZLayer(0),
    ),
    TokenDescriptor::new(
        TokenId::ZLayer(ZLayerToken::Raised),
        "z.raised",
        TokenValue::ZLayer(10),
    ),
    TokenDescriptor::new(
        TokenId::ZLayer(ZLayerToken::Sticky),
        "z.sticky",
        TokenValue::ZLayer(20),
    ),
    TokenDescriptor::new(
        TokenId::ZLayer(ZLayerToken::Overlay),
        "z.overlay",
        TokenValue::ZLayer(30),
    ),
    TokenDescriptor::new(
        TokenId::ZLayer(ZLayerToken::Modal),
        "z.modal",
        TokenValue::ZLayer(40),
    ),
    TokenDescriptor::new(
        TokenId::ZLayer(ZLayerToken::Toast),
        "z.toast",
        TokenValue::ZLayer(50),
    ),
    TokenDescriptor::new(
        TokenId::ZLayer(ZLayerToken::Tooltip),
        "z.tooltip",
        TokenValue::ZLayer(60),
    ),
    TokenDescriptor::new(
        TokenId::ScrollbarWidth(ScrollbarWidthToken::None),
        "scrollbar.width.none",
        TokenValue::ScrollbarWidth(0),
    ),
    TokenDescriptor::new(
        TokenId::ScrollbarWidth(ScrollbarWidthToken::Thin),
        "scrollbar.width.thin",
        TokenValue::ScrollbarWidth(4),
    ),
    TokenDescriptor::new(
        TokenId::ScrollbarWidth(ScrollbarWidthToken::Default),
        "scrollbar.width.default",
        TokenValue::ScrollbarWidth(8),
    ),
    TokenDescriptor::new(
        TokenId::Breakpoint(BreakpointToken::Small),
        "breakpoint.sm",
        TokenValue::Breakpoint(640),
    ),
    TokenDescriptor::new(
        TokenId::Breakpoint(BreakpointToken::Medium),
        "breakpoint.md",
        TokenValue::Breakpoint(768),
    ),
    TokenDescriptor::new(
        TokenId::Breakpoint(BreakpointToken::Large),
        "breakpoint.lg",
        TokenValue::Breakpoint(1024),
    ),
    TokenDescriptor::new(
        TokenId::Breakpoint(BreakpointToken::XLarge),
        "breakpoint.xl",
        TokenValue::Breakpoint(1280),
    ),
    TokenDescriptor::new(
        TokenId::Breakpoint(BreakpointToken::ThreeXLarge),
        "breakpoint.3xl",
        TokenValue::Breakpoint(1600),
    ),
    TokenDescriptor::new(
        TokenId::Breakpoint(BreakpointToken::FourXLarge),
        "breakpoint.4xl",
        TokenValue::Breakpoint(2000),
    ),
    TokenDescriptor::new(
        TokenId::Opacity(OpacityToken::Quarter),
        "opacity.25",
        TokenValue::Opacity(25),
    ),
    TokenDescriptor::new(
        TokenId::Opacity(OpacityToken::Half),
        "opacity.50",
        TokenValue::Opacity(50),
    ),
    TokenDescriptor::new(
        TokenId::Opacity(OpacityToken::ThreeQuarters),
        "opacity.75",
        TokenValue::Opacity(75),
    ),
    TokenDescriptor::new(
        TokenId::Opacity(OpacityToken::Full),
        "opacity.100",
        TokenValue::Opacity(100),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::TranslateX1),
        "transform.translate-x.1",
        TokenValue::Transform(PaintTransform::from_fixed(256, 0, 1_000, 1_000, 0)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::TranslateX2),
        "transform.translate-x.2",
        TokenValue::Transform(PaintTransform::from_fixed(512, 0, 1_000, 1_000, 0)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::TranslateY1),
        "transform.translate-y.1",
        TokenValue::Transform(PaintTransform::from_fixed(0, 256, 1_000, 1_000, 0)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::TranslateY2),
        "transform.translate-y.2",
        TokenValue::Transform(PaintTransform::from_fixed(0, 512, 1_000, 1_000, 0)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::Scale95),
        "transform.scale.95",
        TokenValue::Transform(PaintTransform::from_fixed(0, 0, 950, 950, 0)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::Scale100),
        "transform.scale.100",
        TokenValue::Transform(PaintTransform::from_fixed(0, 0, 1_000, 1_000, 0)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::Scale105),
        "transform.scale.105",
        TokenValue::Transform(PaintTransform::from_fixed(0, 0, 1_050, 1_050, 0)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::Rotate90),
        "transform.rotate.90",
        TokenValue::Transform(PaintTransform::from_fixed(0, 0, 1_000, 1_000, 5_760)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::Rotate180),
        "transform.rotate.180",
        TokenValue::Transform(PaintTransform::from_fixed(0, 0, 1_000, 1_000, 11_520)),
    ),
    TokenDescriptor::new(
        TokenId::Transform(TransformToken::Rotate270),
        "transform.rotate.270",
        TokenValue::Transform(PaintTransform::from_fixed(0, 0, 1_000, 1_000, 17_280)),
    ),
];

/// 登记中的 token 总数；`Theme` 用它确定固定容量。
pub const TOKEN_COUNT: usize = 134;

/// 迭代某一类别的登记项；类别枚举的 `tokens` 使用它。
pub(crate) fn category_tokens(kind: TokenKind) -> impl Iterator<Item = &'static TokenDescriptor> {
    TOKENS
        .iter()
        .filter(move |descriptor| descriptor.id.kind() == kind)
}

#[cfg(test)]
mod tests;
