//! [`Theme`] 到级联引擎 [`ThemeVars`] 的永久主题桥。
//!
//! 将 ZenUI 全部语义颜色 token（`ColorToken`）映射为标准 `--color-<slug>` 自定义属性，
//! 并写入与 Tailwind 4.3.5 一致的公共基础变量（`--spacing`、`--animate-spin`、
//! `--animate-pulse`、`--default-transition-duration`、`--default-transition-timing-function`），
//! 使 `bg-primary`、`bg-primary/50`、`style="color: var(--color-card-foreground)"` 与
//! `Theme::light()`/`dark()`/`high_contrast()`/自定义覆盖保持单一真值源。

use crate::cascade::ThemeVars;
use crate::token::ColorToken;

use super::Theme;

/// 全部 52 个 ZenUI 语义 [`ColorToken`] 及其标准 CSS 自定义属性名（`--color-*`）。
pub const ZENUI_COLOR_TOKENS: &[(ColorToken, &str)] = &[
    (ColorToken::Background, "--color-background"),
    (ColorToken::Surface, "--color-surface"),
    (ColorToken::Foreground, "--color-foreground"),
    (ColorToken::Muted, "--color-muted"),
    (ColorToken::MutedHover, "--color-muted-hover"),
    (ColorToken::MutedPressed, "--color-muted-pressed"),
    (ColorToken::MutedForeground, "--color-muted-foreground"),
    (
        ColorToken::DisabledForeground,
        "--color-disabled-foreground",
    ),
    (ColorToken::Border, "--color-border"),
    (ColorToken::Input, "--color-input"),
    (ColorToken::Primary, "--color-primary"),
    (ColorToken::PrimaryHover, "--color-primary-hover"),
    (ColorToken::PrimaryPressed, "--color-primary-pressed"),
    (ColorToken::PrimaryForeground, "--color-primary-foreground"),
    (ColorToken::Destructive, "--color-destructive"),
    (ColorToken::DestructiveHover, "--color-destructive-hover"),
    (
        ColorToken::DestructiveForeground,
        "--color-destructive-foreground",
    ),
    (ColorToken::Ring, "--color-ring"),
    (ColorToken::RingBorder, "--color-ring-border"),
    (ColorToken::Overlay, "--color-overlay"),
    (ColorToken::Shadow, "--color-shadow"),
    (ColorToken::Success, "--color-success"),
    (ColorToken::Warning, "--color-warning"),
    (ColorToken::Info, "--color-info"),
    (ColorToken::Card, "--color-card"),
    (ColorToken::CardForeground, "--color-card-foreground"),
    (ColorToken::Popover, "--color-popover"),
    (ColorToken::PopoverForeground, "--color-popover-foreground"),
    (ColorToken::Secondary, "--color-secondary"),
    (
        ColorToken::SecondaryForeground,
        "--color-secondary-foreground",
    ),
    (ColorToken::Accent, "--color-accent"),
    (ColorToken::AccentForeground, "--color-accent-foreground"),
    (ColorToken::Chart1, "--color-chart-1"),
    (ColorToken::Chart2, "--color-chart-2"),
    (ColorToken::Chart3, "--color-chart-3"),
    (ColorToken::Chart4, "--color-chart-4"),
    (ColorToken::Chart5, "--color-chart-5"),
    (ColorToken::Sidebar, "--color-sidebar"),
    (ColorToken::SidebarForeground, "--color-sidebar-foreground"),
    (ColorToken::SidebarPrimary, "--color-sidebar-primary"),
    (
        ColorToken::SidebarPrimaryForeground,
        "--color-sidebar-primary-foreground",
    ),
    (ColorToken::SidebarAccent, "--color-sidebar-accent"),
    (
        ColorToken::SidebarAccentForeground,
        "--color-sidebar-accent-foreground",
    ),
    (ColorToken::SidebarBorder, "--color-sidebar-border"),
    (ColorToken::SidebarRing, "--color-sidebar-ring"),
    (ColorToken::SurfaceForeground, "--color-surface-foreground"),
    (ColorToken::Code, "--color-code"),
    (ColorToken::CodeForeground, "--color-code-foreground"),
    (ColorToken::CodeHighlight, "--color-code-highlight"),
    (ColorToken::CodeNumber, "--color-code-number"),
    (ColorToken::Selection, "--color-selection"),
    (
        ColorToken::SelectionForeground,
        "--color-selection-foreground",
    ),
];

/// 返回给定 [`ColorToken`] 对应的标准 CSS 自定义属性名（如 `--color-primary`）。
#[must_use]
pub const fn color_token_css_var(token: ColorToken) -> &'static str {
    match token {
        ColorToken::Background => "--color-background",
        ColorToken::Surface => "--color-surface",
        ColorToken::Foreground => "--color-foreground",
        ColorToken::Muted => "--color-muted",
        ColorToken::MutedHover => "--color-muted-hover",
        ColorToken::MutedPressed => "--color-muted-pressed",
        ColorToken::MutedForeground => "--color-muted-foreground",
        ColorToken::DisabledForeground => "--color-disabled-foreground",
        ColorToken::Border => "--color-border",
        ColorToken::Input => "--color-input",
        ColorToken::Primary => "--color-primary",
        ColorToken::PrimaryHover => "--color-primary-hover",
        ColorToken::PrimaryPressed => "--color-primary-pressed",
        ColorToken::PrimaryForeground => "--color-primary-foreground",
        ColorToken::Destructive => "--color-destructive",
        ColorToken::DestructiveHover => "--color-destructive-hover",
        ColorToken::DestructiveForeground => "--color-destructive-foreground",
        ColorToken::Ring => "--color-ring",
        ColorToken::RingBorder => "--color-ring-border",
        ColorToken::Overlay => "--color-overlay",
        ColorToken::Shadow => "--color-shadow",
        ColorToken::Success => "--color-success",
        ColorToken::Warning => "--color-warning",
        ColorToken::Info => "--color-info",
        ColorToken::Card => "--color-card",
        ColorToken::CardForeground => "--color-card-foreground",
        ColorToken::Popover => "--color-popover",
        ColorToken::PopoverForeground => "--color-popover-foreground",
        ColorToken::Secondary => "--color-secondary",
        ColorToken::SecondaryForeground => "--color-secondary-foreground",
        ColorToken::Accent => "--color-accent",
        ColorToken::AccentForeground => "--color-accent-foreground",
        ColorToken::Chart1 => "--color-chart-1",
        ColorToken::Chart2 => "--color-chart-2",
        ColorToken::Chart3 => "--color-chart-3",
        ColorToken::Chart4 => "--color-chart-4",
        ColorToken::Chart5 => "--color-chart-5",
        ColorToken::Sidebar => "--color-sidebar",
        ColorToken::SidebarForeground => "--color-sidebar-foreground",
        ColorToken::SidebarPrimary => "--color-sidebar-primary",
        ColorToken::SidebarPrimaryForeground => "--color-sidebar-primary-foreground",
        ColorToken::SidebarAccent => "--color-sidebar-accent",
        ColorToken::SidebarAccentForeground => "--color-sidebar-accent-foreground",
        ColorToken::SidebarBorder => "--color-sidebar-border",
        ColorToken::SidebarRing => "--color-sidebar-ring",
        ColorToken::SurfaceForeground => "--color-surface-foreground",
        ColorToken::Code => "--color-code",
        ColorToken::CodeForeground => "--color-code-foreground",
        ColorToken::CodeHighlight => "--color-code-highlight",
        ColorToken::CodeNumber => "--color-code-number",
        ColorToken::Selection => "--color-selection",
        ColorToken::SelectionForeground => "--color-selection-foreground",
    }
}

pub(crate) fn format_rgba_css(rgba: [u8; 4]) -> String {
    let [r, g, b, a] = rgba;
    if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgb({r} {g} {b} / {})", f64::from(a) / 255.0)
    }
}

impl Theme {
    /// 将本主题的语义色与基础公共令牌投影到新的级联 [`ThemeVars`] 中。
    ///
    /// - 全部已填值的 [`ColorToken`] 写入 `--color-<slug>`（供 Tailwind 语义工具类与原始 CSS `var()` 共用）；
    /// - 写入基础 `--spacing`、`--animate-spin`、`--animate-pulse`、`--default-transition-duration` 与
    ///   `--default-transition-timing-function`，确保无 Tailwind 表的原始 CSS 也能引用标准基础变量；
    /// - 不覆盖 Tailwind 4.3.5 调色板/圆角/字号档位（这些由 `CompiledSheet` 主题默认值按需提供）。
    #[must_use]
    pub fn to_cascade_theme_vars(&self) -> ThemeVars {
        let mut vars = ThemeVars::new();
        self.apply_to_cascade_theme_vars(&mut vars);
        vars
    }

    /// 将本主题的语义色与基础公共令牌写入已有 [`ThemeVars`]（覆盖同名变量）。
    pub fn apply_to_cascade_theme_vars(&self, vars: &mut ThemeVars) {
        let _ = vars.insert("--spacing", "0.25rem");
        let _ = vars.insert("--animate-spin", "spin 1s linear infinite");
        let _ = vars.insert(
            "--animate-pulse",
            "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite",
        );
        let _ = vars.insert("--default-transition-duration", "150ms");
        let _ = vars.insert(
            "--default-transition-timing-function",
            "cubic-bezier(0.4, 0, 0.2, 1)",
        );
        for &(token, var_name) in ZENUI_COLOR_TOKENS {
            if let Ok(rgba) = self.color(token) {
                let _ = vars.insert(var_name, format_rgba_css(rgba));
            }
        }
    }
}
