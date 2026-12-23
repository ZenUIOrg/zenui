//! 平台中立的主题契约：light/dark/高对比度值与宿主、应用覆盖。
//!
//! [`Theme`] 把每个 [`TokenId`] 映射到 [`TokenValue`]。内建构造函数给出完整
//! 主题；[`Theme::empty`] 从不完整的自定义主题开始，缺失的 token 在
//! [`Theme::get`] 与类型化访问器上返回 [`MissingToken`]，不会回退默认值。
//! [`Theme::set`] 校验值形状，拒绝把间距值写进颜色 token。
//!
//! 高对比度不是本 crate 能采样的系统状态：宿主按 [`HighContrastColors`] 采样
//! 系统颜色，再交给 [`Theme::high_contrast`]。本模块不依赖平台类型。
//!
//! ```
//! use zenui_style::theme::Theme;
//! use zenui_style::token::{ColorToken, TokenId, TokenValue};
//!
//! let mut theme = Theme::light();
//! theme
//!     .set(
//!         TokenId::Color(ColorToken::Primary),
//!         TokenValue::Color([10, 20, 30, 255]),
//!     )
//!     .expect("a color value fits a color token");
//! assert_eq!(theme.color(ColorToken::Primary), Ok([10, 20, 30, 255]));
//! assert!(Theme::empty().color(ColorToken::Primary).is_err());
//! ```

use std::fmt;

use crate::LetterSpacing;
use crate::PaintTransform;
use crate::token::{
    BorderWidthToken, BreakpointToken, ColorToken, CubicBezier, FontSizeToken, FontWeightToken,
    LetterSpacingToken, LineHeight, LineHeightToken, MotionDurationToken, MotionEasingToken,
    OpacityToken, RadiusToken, RadiusValue, ScrollbarWidthToken, ShadowToken, ShadowValue,
    SpacingToken, TOKEN_COUNT, TOKENS, TokenId, TokenKind, TokenValue, TransformToken, ZLayerToken,
};

pub(crate) mod cascade_bridge;
pub(crate) mod oklch;

#[cfg(test)]
mod tests;

pub use cascade_bridge::{ZENUI_COLOR_TOKENS, color_token_css_var, color_token_from_css_var};
pub use oklch::Oklch;

/// 主题的来源与外观。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// 浅色外观的内建主题。
    Light,
    /// 深色外观的内建主题。
    Dark,
    /// 由宿主系统颜色构造的高对比度主题。
    HighContrast,
    /// 应用定义的主题；可能尚未填满全部 token。
    Custom,
}

impl fmt::Display for ThemeMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::HighContrast => "high-contrast",
            Self::Custom => "custom",
        };
        formatter.write_str(name)
    }
}

/// 宿主为高对比度主题采样的系统颜色；RGBA 字节，alpha 由宿主给出。
///
/// 字段语义是宿主中立的能力，不绑定任何平台的类型或 API。Windows 宿主从
/// `GetSysColor` 采样窗口、文本、按钮、边框与高亮颜色填入这些字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HighContrastColors {
    /// 窗口与页面底色。
    pub window: [u8; 4],
    /// 窗口正文颜色。
    pub window_text: [u8; 4],
    /// 按钮与输入框底色。
    pub button_face: [u8; 4],
    /// 按钮悬停底纹；没有颜色角色取它，宿主仍按系统颜色采样。
    pub button_highlight: [u8; 4],
    /// 按钮按下底纹；没有颜色角色取它，宿主仍按系统颜色采样。
    pub button_shadow: [u8; 4],
    /// 次要、禁用文本颜色。
    pub gray_text: [u8; 4],
    /// 强调与选中颜色。
    pub highlight: [u8; 4],
    /// 强调颜色上的正文颜色。
    pub highlight_text: [u8; 4],
    /// 窗口与控件边框颜色。
    pub window_frame: [u8; 4],
}

/// 一个主题：token 到值的映射。
///
/// `light`、`dark` 与 `high_contrast` 覆盖全部 token；`empty` 从一个没有任何
/// 值的主题开始。应用覆盖走 [`Theme::set`]：从内建主题出发改写个别 token，
/// 或从 `empty` 开始逐项构造自定义主题。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    mode: ThemeMode,
    values: [Option<TokenValue>; TOKEN_COUNT],
}

impl Default for Theme {
    /// 浅色外观；这是没有宿主主题输入时的默认取值集合。
    fn default() -> Self {
        Self::light()
    }
}

impl Theme {
    /// 浅色外观：使用 token 登记的基础值。
    pub fn light() -> Self {
        let mut values = [None; TOKEN_COUNT];
        for descriptor in TOKENS {
            values[descriptor.id().index()] = Some(descriptor.base());
        }
        Self {
            mode: ThemeMode::Light,
            values,
        }
    }

    /// 深色外观：非颜色 token 与浅色主题相同，颜色替换为深色值。
    pub fn dark() -> Self {
        Self::from_colors(ThemeMode::Dark, dark_color)
    }

    /// 高对比度主题：颜色角色映射到宿主采样的系统颜色。
    ///
    /// 系统高对比度没有独立的破坏性、成功、警告与信息颜色：这些角色（含
    /// hover 变体）以及 `primary` 的 hover/pressed 变体都共用 `highlight`；
    /// `overlay` 使用 `window_text` 的 RGB 与 alpha 80，保留遮罩的半透明合成。
    /// 次要控件的悬停与按下底色与静止底色相同：`button_highlight` 与
    /// `button_shadow` 是按钮的边缘色，铺在 `window_text` 正文下面不可读。
    pub fn high_contrast(colors: HighContrastColors) -> Self {
        Self::from_colors(ThemeMode::HighContrast, |token| {
            high_contrast_color(colors, token)
        })
    }

    /// 没有任何值的自定义主题；每个 token 都需要应用通过 [`Theme::set`] 填入。
    pub const fn empty() -> Self {
        Self {
            mode: ThemeMode::Custom,
            values: [None; TOKEN_COUNT],
        }
    }

    fn from_colors(mode: ThemeMode, color: impl Fn(ColorToken) -> [u8; 4]) -> Self {
        let mut values = [None; TOKEN_COUNT];
        for descriptor in TOKENS {
            let id = descriptor.id();
            let value = match id {
                TokenId::Color(token) => TokenValue::Color(color(token)),
                _ => descriptor.base(),
            };
            values[id.index()] = Some(value);
        }
        Self { mode, values }
    }

    /// 主题的模式；应用覆盖不改变它。
    pub const fn mode(&self) -> ThemeMode {
        self.mode
    }

    /// 解析 token 的主题值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]；只有 [`Theme::empty`] 或
    /// 尚未填满的自定义主题会这样，内建主题覆盖全部 token。
    pub fn get(&self, token: TokenId) -> Result<TokenValue, MissingToken> {
        self.values[token.index()].ok_or(MissingToken { token })
    }

    /// 写入或覆盖一个 token 的值。
    ///
    /// 值形状必须与 token 类别一致；不匹配时不改写主题。
    ///
    /// # Errors
    ///
    /// 值形状与 token 类别不一致时返回 [`TokenValueMismatch`]。
    pub fn set(&mut self, token: TokenId, value: TokenValue) -> Result<(), TokenValueMismatch> {
        let expected = token.kind();
        let found = value.kind();
        if expected != found {
            return Err(TokenValueMismatch {
                token,
                expected,
                found,
            });
        }
        self.values[token.index()] = Some(value);
        Ok(())
    }

    /// 颜色 token 的 RGBA 字节。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn color(&self, token: ColorToken) -> Result<[u8; 4], MissingToken> {
        match self.get(TokenId::Color(token))? {
            TokenValue::Color(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 间距 token 的逻辑点值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn spacing(&self, token: SpacingToken) -> Result<i32, MissingToken> {
        match self.get(TokenId::Spacing(token))? {
            TokenValue::Spacing(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 覆盖式滚动条宽度 token 的逻辑点值；`0` 隐藏滚动条。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn scrollbar_width(&self, token: ScrollbarWidthToken) -> Result<i32, MissingToken> {
        match self.get(TokenId::ScrollbarWidth(token))? {
            TokenValue::ScrollbarWidth(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 圆角 token 的值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn radius(&self, token: RadiusToken) -> Result<RadiusValue, MissingToken> {
        match self.get(TokenId::Radius(token))? {
            TokenValue::Radius(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 字号 token 的逻辑点值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn font_size(&self, token: FontSizeToken) -> Result<i32, MissingToken> {
        match self.get(TokenId::FontSize(token))? {
            TokenValue::FontSize(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 字重 token 的值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn font_weight(&self, token: FontWeightToken) -> Result<u16, MissingToken> {
        match self.get(TokenId::FontWeight(token))? {
            TokenValue::FontWeight(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 行高 token 的值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn line_height(&self, token: LineHeightToken) -> Result<LineHeight, MissingToken> {
        match self.get(TokenId::LineHeight(token))? {
            TokenValue::LineHeight(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 字距 token 的值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn letter_spacing(&self, token: LetterSpacingToken) -> Result<LetterSpacing, MissingToken> {
        match self.get(TokenId::LetterSpacing(token))? {
            TokenValue::LetterSpacing(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 边框宽度 token 的逻辑点值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn border_width(&self, token: BorderWidthToken) -> Result<i32, MissingToken> {
        match self.get(TokenId::BorderWidth(token))? {
            TokenValue::BorderWidth(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 阴影 token 的值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn shadow(&self, token: ShadowToken) -> Result<ShadowValue, MissingToken> {
        match self.get(TokenId::Shadow(token))? {
            TokenValue::Shadow(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 动效时长 token 的毫秒数。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn motion_duration(&self, token: MotionDurationToken) -> Result<u16, MissingToken> {
        match self.get(TokenId::MotionDuration(token))? {
            TokenValue::MotionDuration(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 动效曲线 token 的控制点。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn motion_easing(&self, token: MotionEasingToken) -> Result<CubicBezier, MissingToken> {
        match self.get(TokenId::MotionEasing(token))? {
            TokenValue::MotionEasing(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 层叠层级 token 的值。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn z_layer(&self, token: ZLayerToken) -> Result<i16, MissingToken> {
        match self.get(TokenId::ZLayer(token))? {
            TokenValue::ZLayer(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 尺寸条件断点的阈值（逻辑点，最小尺寸）。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn breakpoint(&self, token: BreakpointToken) -> Result<i32, MissingToken> {
        match self.get(TokenId::Breakpoint(token))? {
            TokenValue::Breakpoint(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 不透明度 token 的百分比（0–100）。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn opacity(&self, token: OpacityToken) -> Result<u8, MissingToken> {
        match self.get(TokenId::Opacity(token))? {
            TokenValue::Opacity(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }

    /// 绘制变换 token 的定点分量。
    ///
    /// # Errors
    ///
    /// 主题没有该 token 的值时返回 [`MissingToken`]。
    pub fn transform(&self, token: TransformToken) -> Result<PaintTransform, MissingToken> {
        match self.get(TokenId::Transform(token))? {
            TokenValue::Transform(value) => Ok(value),
            _ => unreachable!("theme values are kind-checked on insert"),
        }
    }
}

fn dark_color(token: ColorToken) -> [u8; 4] {
    match token {
        ColorToken::Background => [10, 10, 10, 255],
        ColorToken::Surface => [22, 22, 22, 255],
        ColorToken::Foreground => [250, 250, 250, 255],
        ColorToken::Muted => [38, 38, 38, 255],
        ColorToken::MutedHover => [38, 38, 38, 255],
        ColorToken::MutedPressed => [77, 77, 77, 255],
        ColorToken::MutedForeground => [161, 161, 161, 255],
        ColorToken::DisabledForeground => [86, 86, 86, 255],
        ColorToken::Border => [255, 255, 255, 26],
        ColorToken::Input => [255, 255, 255, 38],
        ColorToken::Primary => [229, 229, 229, 255],
        ColorToken::PrimaryHover => [185, 185, 185, 255],
        ColorToken::PrimaryPressed => [163, 163, 163, 255],
        ColorToken::PrimaryForeground => [23, 23, 23, 255],
        ColorToken::Destructive => [255, 101, 104, 255],
        ColorToken::DestructiveHover => [206, 83, 85, 255],
        ColorToken::DestructiveForeground => [250, 250, 250, 255],
        ColorToken::Ring => [115, 115, 115, 255],
        ColorToken::RingBorder => [63, 63, 63, 255],
        ColorToken::Overlay => [0, 0, 0, 128],
        ColorToken::Shadow => [0, 0, 0, 128],
        ColorToken::Success => [74, 222, 128, 255],
        ColorToken::Warning => [250, 204, 21, 255],
        ColorToken::Info => [34, 211, 238, 255],
        ColorToken::Card => [23, 23, 23, 255],
        ColorToken::CardForeground => [250, 250, 250, 255],
        ColorToken::Popover => [23, 23, 23, 255],
        ColorToken::PopoverForeground => [250, 250, 250, 255],
        ColorToken::Secondary => [38, 38, 38, 255],
        ColorToken::SecondaryForeground => [250, 250, 250, 255],
        ColorToken::Accent => [38, 38, 38, 255],
        ColorToken::AccentForeground => [250, 250, 250, 255],
        ColorToken::Chart1 => [145, 197, 255, 255],
        ColorToken::Chart2 => [50, 128, 255, 255],
        ColorToken::Chart3 => [21, 93, 252, 255],
        ColorToken::Chart4 => [20, 71, 230, 255],
        ColorToken::Chart5 => [25, 60, 184, 255],
        ColorToken::Sidebar => [23, 23, 23, 255],
        ColorToken::SidebarForeground => [250, 250, 250, 255],
        ColorToken::SidebarPrimary => [20, 71, 230, 255],
        ColorToken::SidebarPrimaryForeground => [250, 250, 250, 255],
        ColorToken::SidebarAccent => [38, 38, 38, 255],
        ColorToken::SidebarAccentForeground => [250, 250, 250, 255],
        ColorToken::SidebarBorder => [255, 255, 255, 26],
        ColorToken::SidebarRing => [115, 115, 115, 255],
        ColorToken::SurfaceForeground => [161, 161, 161, 255],
        ColorToken::Code => [22, 22, 22, 255],
        ColorToken::CodeForeground => [161, 161, 161, 255],
        ColorToken::CodeHighlight => [38, 38, 38, 255],
        ColorToken::CodeNumber => [164, 164, 164, 255],
        ColorToken::Selection => [229, 229, 229, 255],
        ColorToken::SelectionForeground => [23, 23, 23, 255],
    }
}

const fn high_contrast_color(colors: HighContrastColors, token: ColorToken) -> [u8; 4] {
    match token {
        ColorToken::Background
        | ColorToken::Input
        | ColorToken::Surface
        | ColorToken::Card
        | ColorToken::Popover
        | ColorToken::Code
        | ColorToken::Sidebar => colors.window,
        ColorToken::Foreground
        | ColorToken::CardForeground
        | ColorToken::PopoverForeground
        | ColorToken::SurfaceForeground
        | ColorToken::CodeForeground
        | ColorToken::SidebarForeground
        | ColorToken::SecondaryForeground
        | ColorToken::SidebarAccentForeground => colors.window_text,
        // 两套系统高对比度主题里 `button_highlight` 与 `button_face` 互为反色：
        // 悬停底色取它时，`window_text` 正文与底色同色。
        ColorToken::Muted
        | ColorToken::Secondary
        | ColorToken::CodeHighlight
        | ColorToken::SidebarAccent
        | ColorToken::MutedHover
        | ColorToken::MutedPressed => colors.button_face,
        ColorToken::MutedForeground | ColorToken::DisabledForeground | ColorToken::CodeNumber => {
            colors.gray_text
        }
        ColorToken::Border | ColorToken::Shadow | ColorToken::SidebarBorder => colors.window_frame,
        ColorToken::Primary
        | ColorToken::PrimaryHover
        | ColorToken::PrimaryPressed
        | ColorToken::SidebarPrimary => colors.highlight,
        ColorToken::PrimaryForeground
        | ColorToken::DestructiveForeground
        | ColorToken::SidebarPrimaryForeground
        | ColorToken::AccentForeground
        | ColorToken::SelectionForeground => colors.highlight_text,
        ColorToken::Destructive | ColorToken::DestructiveHover => colors.highlight,
        ColorToken::Ring | ColorToken::RingBorder | ColorToken::SidebarRing => colors.highlight,
        ColorToken::Overlay => with_alpha(colors.window_text, 80),
        ColorToken::Accent | ColorToken::Selection => colors.highlight,
        ColorToken::Success
        | ColorToken::Warning
        | ColorToken::Info
        | ColorToken::Chart1
        | ColorToken::Chart2
        | ColorToken::Chart3
        | ColorToken::Chart4
        | ColorToken::Chart5 => colors.highlight,
    }
}

const fn with_alpha(color: [u8; 4], alpha: u8) -> [u8; 4] {
    [color[0], color[1], color[2], alpha]
}

/// 主题没有请求的 token 值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingToken {
    token: TokenId,
}

impl MissingToken {
    /// 缺失值的 token。
    pub const fn token(self) -> TokenId {
        self.token
    }
}

impl fmt::Display for MissingToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "theme has no value for token `{}`",
            self.token.name()
        )
    }
}

impl std::error::Error for MissingToken {}

/// 主题值的形状与 token 类别不一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TokenValueMismatch {
    token: TokenId,
    expected: TokenKind,
    found: TokenKind,
}

impl TokenValueMismatch {
    /// 被写入的 token。
    pub const fn token(self) -> TokenId {
        self.token
    }

    /// token 要求的类别。
    pub const fn expected(self) -> TokenKind {
        self.expected
    }

    /// 实际给出的值类别。
    pub const fn found(self) -> TokenKind {
        self.found
    }
}

impl fmt::Display for TokenValueMismatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "token `{}` expects a {} value, found {}",
            self.token.name(),
            self.expected,
            self.found
        )
    }
}

impl std::error::Error for TokenValueMismatch {}
