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

use std::collections::BTreeMap;
use std::fmt;

use crate::LetterSpacing;
use crate::PaintTransform;
use crate::cascade::PropertyId;
use crate::token::{
    BorderWidthToken, BreakpointToken, ColorToken, CubicBezier, FontSizeToken, FontWeightToken,
    LetterSpacingToken, LineHeight, LineHeightToken, MotionDurationToken, MotionEasingToken,
    OpacityToken, RadiusToken, RadiusValue, ScrollbarWidthToken, ShadowToken, ShadowValue,
    SpacingToken, SpacingUnit, TOKEN_COUNT, TOKENS, TokenId, TokenKind, TokenValue, TransformToken,
    ZLayerToken,
};

const DEFAULT_FOCUS_RING_WIDTH_PX: u8 = 3;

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

/// 纯数据变量驱动的 shadcn 风格预设（零额外样式表、运行期 O(1) 实时切换）。
///
/// 五套预设只调整全局 CSS 变量（`--radius`、`--radius-control`、`--spacing` 与 `--focus-ring-width`），
/// 在同一套 canonical 组件皮肤上即时呈现不同密度、圆角与焦点环风格；可与任意亮/暗/高对比度或自定义色板正交组合。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StylePreset {
    /// 现代均衡基线（`--radius: 10px`、`--radius-control: var(--radius-lg)`、`--spacing: 0.25rem`、`--focus-ring-width: 3px`）。
    Nova,
    /// 舒展经典风格（`--radius: 10px`、`--radius-control: var(--radius-lg)`、`--spacing: 0.28125rem`、`--focus-ring-width: 3px`）。
    Vega,
    /// 柔润胶囊控件风格（`--radius: 12px`、控件全圆角胶囊而卡片保持圆角矩形、`--spacing: 0.28125rem`、`--focus-ring-width: 3px`）。
    Maia,
    /// 利落直角工具风格（`--radius: 0px`、`--spacing: 0.25rem`、`--focus-ring-width: 1px`）。
    Lyra,
    /// 紧凑桌面 IDE 密度（`--radius: 8px`、`--spacing: 0.21875rem`、`--focus-ring-width: 2px`）。
    Mira,
}

/// 写入主题开放自定义变量（`--*`）时名称非法或长度超限的错误。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum InvalidThemeVarError {
    /// 变量名不是合法 CSS 自定义属性名（必须以 `--` 开头且包含至少一个后续字节）。
    InvalidName(String),
    /// 变量名或变量值超过有界字节上限。
    TooLong {
        /// 触发超限的变量名。
        name: String,
    },
}

impl fmt::Display for InvalidThemeVarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => {
                write!(f, "invalid theme CSS custom property name `{name}`")
            }
            Self::TooLong { name } => {
                write!(f, "theme CSS custom property `{name}` exceeds length limit")
            }
        }
    }
}

impl std::error::Error for InvalidThemeVarError {}

/// 一个主题：token 到值的映射与全局变量驱动参数。
///
/// `light`、`dark` 与 `high_contrast` 覆盖全部 token；`empty` 从一个没有任何
/// 值的主题开始。应用覆盖走 [`Theme::set`]、[`Theme::with_radius`]、[`Theme::with_control_radius`]、
/// [`Theme::with_focus_ring_width`]、[`Theme::with_spacing_unit`]、[`Theme::with_style_preset`]
/// 与开放 [`Theme::set_custom_var`]：从内建主题出发改写局部变量，或从 `empty` 开始逐项构造自定义主题。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    mode: ThemeMode,
    values: [Option<TokenValue>; TOKEN_COUNT],
    derived_radius_overrides: u8,
    spacing_unit: Option<SpacingUnit>,
    control_radius: Option<RadiusValue>,
    focus_ring_width_px: u8,
    custom_vars: BTreeMap<String, String>,
}

impl Default for Theme {
    /// 浅色外观；这是没有宿主主题输入时的默认取值集合。
    fn default() -> Self {
        Self::light()
    }
}

impl Theme {
    /// 浅色外观：使用 token 登记的基础值（等同于 Nova 风格预设）。
    pub fn light() -> Self {
        let mut values = [None; TOKEN_COUNT];
        for descriptor in TOKENS {
            values[descriptor.id().index()] = Some(descriptor.base());
        }
        Self {
            mode: ThemeMode::Light,
            values,
            derived_radius_overrides: 0,
            spacing_unit: None,
            control_radius: None,
            focus_ring_width_px: DEFAULT_FOCUS_RING_WIDTH_PX,
            custom_vars: BTreeMap::new(),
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
            derived_radius_overrides: 0,
            spacing_unit: None,
            control_radius: None,
            focus_ring_width_px: DEFAULT_FOCUS_RING_WIDTH_PX,
            custom_vars: BTreeMap::new(),
        }
    }

    /// 浅色 Nova 预设（现代均衡基线，与 [`Theme::light`] 完全一致）。
    #[must_use]
    pub fn nova() -> Self {
        Self::light().with_style_preset(StylePreset::Nova)
    }

    /// 浅色 Vega 预设（舒展间距 `0.28125rem`）。
    #[must_use]
    pub fn vega() -> Self {
        Self::light().with_style_preset(StylePreset::Vega)
    }

    /// 浅色 Maia 预设（柔润 `12px` 基底圆角 + 胶囊控件 `--radius-control` + `0.28125rem` 间距）。
    #[must_use]
    pub fn maia() -> Self {
        Self::light().with_style_preset(StylePreset::Maia)
    }

    /// 浅色 Lyra 预设（全直角 `0px` 圆角 + `1px` 利落焦点环）。
    #[must_use]
    pub fn lyra() -> Self {
        Self::light().with_style_preset(StylePreset::Lyra)
    }

    /// 浅色 Mira 预设（紧凑桌面密度 `0.21875rem` + `8px` 基底圆角 + `2px` 焦点环）。
    #[must_use]
    pub fn mira() -> Self {
        Self::light().with_style_preset(StylePreset::Mira)
    }

    /// 在保留当前色板与模式（light/dark/高对比度/自定义）的前提下应用纯数据 [`StylePreset`]。
    #[must_use]
    pub fn with_style_preset(mut self, preset: StylePreset) -> Self {
        let default_large = TokenId::Radius(RadiusToken::Large).descriptor().base();
        match preset {
            StylePreset::Nova => {
                self.values[TokenId::Radius(RadiusToken::Large).index()] = Some(default_large);
                self.spacing_unit = None;
                self.control_radius = None;
                self.focus_ring_width_px = DEFAULT_FOCUS_RING_WIDTH_PX;
            }
            StylePreset::Vega => {
                self.values[TokenId::Radius(RadiusToken::Large).index()] = Some(default_large);
                self.spacing_unit = Some(SpacingUnit::rem_q64(18));
                self.control_radius = None;
                self.focus_ring_width_px = DEFAULT_FOCUS_RING_WIDTH_PX;
            }
            StylePreset::Maia => {
                self.set_radius(RadiusValue::Points(12));
                self.spacing_unit = Some(SpacingUnit::rem_q64(18));
                self.control_radius = Some(RadiusValue::Full);
                self.focus_ring_width_px = DEFAULT_FOCUS_RING_WIDTH_PX;
            }
            StylePreset::Lyra => {
                self.set_radius(RadiusValue::Points(0));
                self.spacing_unit = None;
                self.control_radius = None;
                self.focus_ring_width_px = 1;
            }
            StylePreset::Mira => {
                self.set_radius(RadiusValue::Points(8));
                self.spacing_unit = Some(SpacingUnit::rem_q64(14));
                self.control_radius = None;
                self.focus_ring_width_px = 2;
            }
        }
        self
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
        Self {
            mode,
            values,
            derived_radius_overrides: 0,
            spacing_unit: None,
            control_radius: None,
            focus_ring_width_px: DEFAULT_FOCUS_RING_WIDTH_PX,
            custom_vars: BTreeMap::new(),
        }
    }

    /// 仅记录 CSS 投影语义依赖显式钉死的 6 个派生圆角档位，避免其余 128 个 token 破坏 `PartialEq`。
    const fn derived_radius_bit(token: TokenId) -> u8 {
        match token {
            TokenId::Radius(RadiusToken::Small) => 1 << 0,
            TokenId::Radius(RadiusToken::Medium) => 1 << 1,
            TokenId::Radius(RadiusToken::XLarge) => 1 << 2,
            TokenId::Radius(RadiusToken::TwoXLarge) => 1 << 3,
            TokenId::Radius(RadiusToken::ThreeXLarge) => 1 << 4,
            TokenId::Radius(RadiusToken::FourXLarge) => 1 << 5,
            _ => 0,
        }
    }

    pub(crate) const fn is_derived_radius_overridden(&self, token: RadiusToken) -> bool {
        (self.derived_radius_overrides & Self::derived_radius_bit(TokenId::Radius(token))) != 0
    }

    /// 单旋钮设置全局基底圆角 `--radius`（写入 `RadiusToken::Large`）。
    ///
    /// `--radius-lg` 直接跟随 `--radius`，未被单独覆写的其余 6 档圆角（`--radius-sm`、`--radius-md`、
    /// `--radius-xl`、`--radius-2xl`、`--radius-3xl`、`--radius-4xl`）自动按
    /// `calc(var(--radius) * {0.6..2.6})` 等比派生。
    pub fn set_radius(&mut self, value: RadiusValue) {
        let id = TokenId::Radius(RadiusToken::Large);
        self.values[id.index()] = Some(TokenValue::Radius(value));
    }

    /// 链式单旋钮设置全局基底圆角 `--radius`。
    #[must_use]
    pub fn with_radius(mut self, value: RadiusValue) -> Self {
        self.set_radius(value);
        self
    }

    /// 设置交互控件专用圆角 `--radius-control`（`None` 恢复默认派生 `var(--radius-lg)`）。
    pub fn set_control_radius(&mut self, value: Option<RadiusValue>) {
        self.control_radius = value;
    }

    /// 链式设置交互控件专用圆角 `--radius-control`（例如 `RadiusValue::Full` 实现 Maia 胶囊按钮而卡片保持圆角矩形）。
    #[must_use]
    pub fn with_control_radius(mut self, value: RadiusValue) -> Self {
        self.control_radius = Some(value);
        self
    }

    /// 当前显式设置的交互控件圆角覆写（`None` 表示跟随 `var(--radius-lg)`）。
    #[must_use]
    pub const fn control_radius(&self) -> Option<RadiusValue> {
        self.control_radius
    }

    /// 设置全局焦点/非法状态环宽度 `--focus-ring-width`（逻辑像素，默认 `3`）。
    pub fn set_focus_ring_width(&mut self, px: u8) {
        self.focus_ring_width_px = px;
    }

    /// 链式设置全局焦点/非法状态环宽度 `--focus-ring-width`（逻辑像素）。
    #[must_use]
    pub fn with_focus_ring_width(mut self, px: u8) -> Self {
        self.focus_ring_width_px = px;
        self
    }

    /// 当前生效的全局焦点环宽度（逻辑像素，默认 `3`）。
    #[must_use]
    pub const fn focus_ring_width(&self) -> u8 {
        self.focus_ring_width_px
    }

    /// 设置高精度定点 `--spacing` 密度基准（`None` 恢复默认 `0.25rem` 或 `SpacingToken::Step1`）。
    pub fn set_spacing_unit(&mut self, unit: Option<SpacingUnit>) {
        self.spacing_unit = unit;
    }

    /// 链式设置高精度定点 `--spacing` 密度基准。
    #[must_use]
    pub fn with_spacing_unit(mut self, unit: SpacingUnit) -> Self {
        self.spacing_unit = Some(unit);
        self
    }

    /// 当前显式设置的定点 `--spacing` 密度基准（若未显式设置则为 `None`）。
    #[must_use]
    pub const fn spacing_unit(&self) -> Option<SpacingUnit> {
        self.spacing_unit
    }

    /// 写入或覆盖一条开放 CSS 自定义变量（`--*`），在投影至级联 [`crate::cascade::ThemeVars`] 时以最高主题优先级生效。
    ///
    /// # Errors
    ///
    /// `name` 不是合法 CSS 自定义属性名时返回 [`InvalidThemeVarError::InvalidName`]；
    /// 名称或值超过驻留字节上限时返回 [`InvalidThemeVarError::TooLong`]。
    pub fn set_custom_var(
        &mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), InvalidThemeVarError> {
        let name = name.into();
        let value = value.into();
        if !PropertyId::is_valid_custom_name(&name) {
            return Err(InvalidThemeVarError::InvalidName(name));
        }
        if name.len() > crate::cascade::MAX_INTERNED_NAME_BYTES
            || value.len() > crate::cascade::MAX_INTERNED_VALUE_BYTES
        {
            return Err(InvalidThemeVarError::TooLong { name });
        }
        self.custom_vars.insert(name, value);
        Ok(())
    }

    /// 移除一条已登记的开放自定义变量（若存在则返回原值）。
    pub fn remove_custom_var(&mut self, name: &str) -> Option<String> {
        self.custom_vars.remove(name)
    }

    /// 只读访问本主题附加的开放自定义变量表（按名称确定性排序）。
    #[must_use]
    pub fn custom_vars(&self) -> &BTreeMap<String, String> {
        &self.custom_vars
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
        self.derived_radius_overrides |= Self::derived_radius_bit(token);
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
