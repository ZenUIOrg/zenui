//! 内建视觉调色板（[`Theme`] 的单源派生视图）与已解析颜色字面值解包。

use zenui_style::Color;
use zenui_style::theme::{MissingToken, Theme, ThemeMode};
use zenui_style::token::ColorToken;

/// 场景与渲染层绘制内建视觉时使用的调色板；各字段是 RGBA 字节，按目标视图的转移
/// 函数解释。
///
/// 调色板只是 [`Theme`] 的派生视图：[`RenderPalette::from_theme`] 是唯一的
/// 构造入口，把颜色 token 映射到字段。场景在构建时从 [`crate::SceneEnv`] 的
/// 主题派生调色板，绘制记录缓存与 GPU 渲染器只使用场景携带的那一份；
/// 没有与主题并列的内建 palette，也没有静默回退。
///
/// 纯色（0 或 255）在两种 BGRA 格式下写出相同的字节；中间调在 sRGB 视图上
/// 会再经过一次传输编码。显示用途应请求非 sRGB 视图；只有 sRGB 视图时需要
/// 显式的转换或 blit。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderPalette {
    /// 目标清屏色。
    pub background: [u8; 4],
    /// `view` / `form` 容器底色。
    pub surface: [u8; 4],
    /// 按钮、输入框与复选框底色。
    pub control: [u8; 4],
    /// 指针悬停时的控件底色。
    pub control_hover: [u8; 4],
    /// 指针按下时的控件底色。
    pub control_pressed: [u8; 4],
    /// 默认文本颜色。
    pub text: [u8; 4],
    /// 次要文本颜色。
    pub text_muted: [u8; 4],
    /// 强调色背景上的文本颜色。
    pub text_inverse: [u8; 4],
    /// 禁用文本颜色。
    pub text_disabled: [u8; 4],
    /// 控件边框。
    pub border: [u8; 4],
    /// 选中、按下与 preedit 下划线。
    pub accent: [u8; 4],
    /// 悬停时的强调色。
    pub accent_hover: [u8; 4],
    /// 按下时的强调色。
    pub accent_pressed: [u8; 4],
    /// 危险操作的底色。
    pub danger: [u8; 4],
    /// 悬停时的危险色。
    pub danger_hover: [u8; 4],
    /// 焦点环的默认颜色；`outline` 未声明颜色时使用。
    pub ring: [u8; 4],
    /// 焦点环外沿的颜色。
    pub ring_border: [u8; 4],
    /// selection 高亮。
    pub selection: [u8; 4],
    /// caret。
    pub caret: [u8; 4],
    /// 滚动条轨道。
    pub scrollbar_track: [u8; 4],
    /// 滚动条 thumb。
    pub scrollbar_thumb: [u8; 4],
}

/// 选区高亮的 alpha：强调色半透明覆盖，选中文字仍可读。
const SELECTION_ALPHA: u8 = 80;
/// 浅色主题滚动条轨道的 alpha；深色主题使用略高的 [`DARK_SCROLLBAR_TRACK_ALPHA`]。
const SCROLLBAR_TRACK_ALPHA: u8 = 28;
/// 深色主题滚动条轨道的 alpha。
const DARK_SCROLLBAR_TRACK_ALPHA: u8 = 32;
/// 滚动条 thumb 的 alpha。
const SCROLLBAR_THUMB_ALPHA: u8 = 190;

impl RenderPalette {
    /// 从主题解析绘制调色板。
    ///
    /// 直接映射的颜色 token：
    ///
    /// | 字段 | token |
    /// | --- | --- |
    /// | `background` | `color.background` |
    /// | `surface` | `color.surface` |
    /// | `control` / `control_hover` / `control_pressed` | `color.muted` / `color.muted-hover` / `color.muted-pressed` |
    /// | `text` | `color.foreground` |
    /// | `text_muted` | `color.muted-foreground` |
    /// | `text_inverse` | `color.primary-foreground` |
    /// | `text_disabled` | `color.disabled-foreground` |
    /// | `border` | `color.border` |
    /// | `accent` / `accent_hover` / `accent_pressed` | `color.primary` / `color.primary-hover` / `color.primary-pressed` |
    /// | `danger` / `danger_hover` | `color.destructive` / `color.destructive-hover` |
    /// | `ring` / `ring_border` | `color.ring` / `color.ring-border` |
    ///
    /// 没有独立 token 的字段由基础 token 按文档化的 alpha 派生：
    ///
    /// - `selection` 是 `color.primary` 的 RGB 加 80 alpha；内建主题下
    ///   `color.selection` 与 `color.primary` 取值相同；
    /// - `caret` 是 `color.foreground`；
    /// - light 与自定义主题的 `scrollbar_track` 是 `color.foreground` 的 RGB 加
    ///   28 alpha，dark 用 32 alpha；高对比度用不透明的 `color.muted`；
    /// - light、dark 与自定义主题的 `scrollbar_thumb` 是
    ///   `color.muted-foreground` 的 RGB 加 190 alpha；高对比度用不透明的
    ///   `color.border`。
    ///
    /// # Errors
    ///
    /// 主题缺少任一被映射的颜色 token 时返回 [`MissingToken`]；不回退默认值。
    pub fn from_theme(theme: &Theme) -> Result<Self, MissingToken> {
        let color = |token| theme.color(token);
        Ok(Self {
            background: color(ColorToken::Background)?,
            surface: color(ColorToken::Surface)?,
            control: color(ColorToken::Muted)?,
            control_hover: color(ColorToken::MutedHover)?,
            control_pressed: color(ColorToken::MutedPressed)?,
            text: color(ColorToken::Foreground)?,
            text_muted: color(ColorToken::MutedForeground)?,
            text_inverse: color(ColorToken::PrimaryForeground)?,
            text_disabled: color(ColorToken::DisabledForeground)?,
            border: color(ColorToken::Border)?,
            accent: color(ColorToken::Primary)?,
            accent_hover: color(ColorToken::PrimaryHover)?,
            accent_pressed: color(ColorToken::PrimaryPressed)?,
            danger: color(ColorToken::Destructive)?,
            danger_hover: color(ColorToken::DestructiveHover)?,
            ring: color(ColorToken::Ring)?,
            ring_border: color(ColorToken::RingBorder)?,
            selection: with_alpha(color(ColorToken::Primary)?, SELECTION_ALPHA),
            caret: color(ColorToken::Foreground)?,
            scrollbar_track: match theme.mode() {
                ThemeMode::HighContrast => color(ColorToken::Muted)?,
                ThemeMode::Dark => {
                    with_alpha(color(ColorToken::Foreground)?, DARK_SCROLLBAR_TRACK_ALPHA)
                }
                ThemeMode::Light | ThemeMode::Custom => {
                    with_alpha(color(ColorToken::Foreground)?, SCROLLBAR_TRACK_ALPHA)
                }
            },
            scrollbar_thumb: match theme.mode() {
                ThemeMode::HighContrast => color(ColorToken::Border)?,
                ThemeMode::Light | ThemeMode::Dark | ThemeMode::Custom => {
                    with_alpha(color(ColorToken::MutedForeground)?, SCROLLBAR_THUMB_ALPHA)
                }
            },
        })
    }
}

/// 场景解析后的颜色字面值到 RGBA 字节。
///
/// 场景在样式解析时已把 class token 与 inline [`Color::Token`] 都展开为
/// [`Color::Literal`]；绘制不再按调色板分派语义角色。
///
/// # Panics
///
/// 未解析的颜色 token 到达绘制说明场景样式解析被绕过，是内部不变量错误。
pub(crate) fn resolve_color(color: Color) -> [u8; 4] {
    match color {
        Color::Literal(rgba) => rgba,
        Color::Token(token) => {
            unreachable!("scene style resolution expands color tokens before paint: {token:?}")
        }
        Color::TokenAlpha(token, percent) => {
            unreachable!(
                "scene style resolution expands alpha color tokens before paint: {token:?}/{percent}"
            )
        }
    }
}

const fn with_alpha(color: [u8; 4], alpha: u8) -> [u8; 4] {
    [color[0], color[1], color[2], alpha]
}

#[cfg(test)]
mod tests {
    use zenui_style::Color;
    use zenui_style::theme::HighContrastColors;

    use super::*;

    const COLORS: HighContrastColors = HighContrastColors {
        window: [1, 2, 3, 255],
        window_text: [4, 5, 6, 255],
        button_face: [7, 8, 9, 255],
        button_highlight: [10, 11, 12, 255],
        button_shadow: [13, 14, 15, 255],
        gray_text: [16, 17, 18, 255],
        highlight: [19, 20, 21, 255],
        highlight_text: [22, 23, 24, 255],
        window_frame: [25, 26, 27, 255],
    };

    #[test]
    fn high_contrast_maps_every_palette_field_to_a_system_color() {
        let palette = RenderPalette::from_theme(&Theme::high_contrast(COLORS))
            .expect("the built-in high-contrast theme covers every token");
        assert_eq!(palette.background, COLORS.window);
        assert_eq!(palette.surface, COLORS.window);
        assert_eq!(palette.control, COLORS.button_face);
        assert_eq!(palette.control_hover, COLORS.button_face);
        assert_eq!(palette.control_pressed, COLORS.button_face);
        assert_eq!(palette.accent, COLORS.highlight);
        assert_eq!(palette.accent_hover, COLORS.highlight);
        assert_eq!(palette.accent_pressed, COLORS.highlight);
        assert_eq!(palette.danger, COLORS.highlight);
        assert_eq!(palette.danger_hover, COLORS.highlight);
        assert_eq!(palette.ring, COLORS.highlight);
        assert_eq!(palette.ring_border, COLORS.highlight);
        assert_eq!(palette.text, COLORS.window_text);
        assert_eq!(palette.text_muted, COLORS.gray_text);
        assert_eq!(palette.text_inverse, COLORS.highlight_text);
        assert_eq!(palette.text_disabled, COLORS.gray_text);
        assert_eq!(palette.border, COLORS.window_frame);
        assert_eq!(palette.caret, COLORS.window_text);
        assert_eq!(palette.selection, [19, 20, 21, 80]);
        assert_eq!(palette.scrollbar_track, COLORS.button_face);
        assert_eq!(palette.scrollbar_thumb, COLORS.window_frame);
    }

    #[test]
    fn explicit_literal_colors_are_not_remapped_by_high_contrast() {
        let literal = [40, 41, 42, 43];
        assert_eq!(resolve_color(Color::Literal(literal)), literal);
    }

    #[test]
    fn the_light_theme_palette_follows_the_theme_roles() {
        let theme = Theme::light();
        let palette = RenderPalette::from_theme(&theme).expect("the light theme is complete");
        assert_eq!(
            palette.background,
            theme.color(ColorToken::Background).unwrap()
        );
        assert_eq!(palette.surface, theme.color(ColorToken::Surface).unwrap());
        assert_eq!(palette.control, theme.color(ColorToken::Muted).unwrap());
        assert_eq!(palette.text, theme.color(ColorToken::Foreground).unwrap());
        assert_eq!(palette.accent, theme.color(ColorToken::Primary).unwrap());
        let primary = theme.color(ColorToken::Primary).unwrap();
        assert_eq!(palette.selection, [primary[0], primary[1], primary[2], 80]);
        assert_eq!(palette.caret, theme.color(ColorToken::Foreground).unwrap());
        let fg = theme.color(ColorToken::Foreground).unwrap();
        let muted_fg = theme.color(ColorToken::MutedForeground).unwrap();
        assert_eq!(palette.scrollbar_track, [fg[0], fg[1], fg[2], 28]);
        assert_eq!(
            palette.scrollbar_thumb,
            [muted_fg[0], muted_fg[1], muted_fg[2], 190]
        );
    }

    #[test]
    fn the_dark_theme_palette_follows_the_theme_roles() {
        let palette =
            RenderPalette::from_theme(&Theme::dark()).expect("the dark theme is complete");
        assert_eq!(palette.background, [10, 10, 10, 255]);
        assert_eq!(palette.surface, [22, 22, 22, 255]);
        assert_eq!(palette.text, [250, 250, 250, 255]);
        assert_eq!(palette.accent, [229, 229, 229, 255]);
        assert_eq!(palette.selection, [229, 229, 229, 80]);
        assert_eq!(palette.scrollbar_track, [250, 250, 250, 32]);
        assert_eq!(palette.scrollbar_thumb, [161, 161, 161, 190]);
    }

    #[test]
    fn a_custom_theme_derives_the_documented_alphas() {
        use zenui_style::token::{TokenId, TokenValue};

        let mut theme = Theme::empty();
        let mut set = |token: ColorToken, rgba: [u8; 4]| {
            theme
                .set(TokenId::Color(token), TokenValue::Color(rgba))
                .expect("a color value fits a color token");
        };
        set(ColorToken::Background, [1, 1, 1, 255]);
        set(ColorToken::Surface, [2, 2, 2, 255]);
        set(ColorToken::Foreground, [4, 5, 6, 255]);
        set(ColorToken::Muted, [7, 8, 9, 255]);
        set(ColorToken::MutedHover, [8, 9, 10, 255]);
        set(ColorToken::MutedPressed, [9, 10, 11, 255]);
        set(ColorToken::MutedForeground, [10, 11, 12, 255]);
        set(ColorToken::DisabledForeground, [11, 12, 13, 255]);
        set(ColorToken::Border, [12, 13, 14, 255]);
        set(ColorToken::Primary, [13, 14, 15, 255]);
        set(ColorToken::PrimaryHover, [14, 15, 16, 255]);
        set(ColorToken::PrimaryPressed, [15, 16, 17, 255]);
        set(ColorToken::PrimaryForeground, [16, 17, 18, 255]);
        set(ColorToken::Destructive, [17, 18, 19, 255]);
        set(ColorToken::DestructiveHover, [18, 19, 20, 255]);
        set(ColorToken::Ring, [19, 20, 21, 255]);
        set(ColorToken::RingBorder, [20, 21, 22, 255]);

        let palette = RenderPalette::from_theme(&theme).expect("every mapped token is set");
        assert_eq!(theme.mode(), ThemeMode::Custom);
        assert_eq!(palette.background, [1, 1, 1, 255]);
        assert_eq!(palette.surface, [2, 2, 2, 255]);
        assert_eq!(palette.control, [7, 8, 9, 255]);
        assert_eq!(palette.text, [4, 5, 6, 255]);
        assert_eq!(palette.ring, [19, 20, 21, 255]);
        assert_eq!(palette.ring_border, [20, 21, 22, 255]);
        assert_eq!(palette.selection, [13, 14, 15, 80]);
        assert_eq!(palette.caret, [4, 5, 6, 255]);
        assert_eq!(palette.scrollbar_track, [4, 5, 6, 28]);
        assert_eq!(palette.scrollbar_thumb, [10, 11, 12, 190]);
    }

    #[test]
    fn a_missing_palette_token_is_an_explicit_error() {
        let error = RenderPalette::from_theme(&Theme::empty()).expect_err("the empty theme");
        assert_eq!(
            error.token(),
            zenui_style::token::TokenId::Color(ColorToken::Background)
        );
    }
}
