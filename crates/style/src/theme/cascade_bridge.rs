//! [`Theme`] 到级联引擎 [`ThemeVars`] 的永久主题桥。
//!
//! 将 ZenUI 全部语义颜色 token（`ColorToken`）映射为标准 `--color-<slug>` 自定义属性，
//! 并写入与 Tailwind 4.3.5 一致的公共基础变量（`--spacing`、`--animate-spin`、
//! `--animate-pulse`、`--default-transition-duration`、`--default-transition-timing-function`），
//! 使 `bg-primary`、`bg-primary/50`、`style="color: var(--color-card-foreground)"` 与
//! `Theme::light()`/`dark()`/`high_contrast()`/自定义覆盖保持单一真值源。

use std::sync::{Arc, OnceLock};

use crate::cascade::ThemeVars;
use crate::token::{
    ColorToken, FontSizeToken, FontWeightToken, LetterSpacingToken, LineHeightToken,
    MotionDurationToken, MotionEasingToken, RadiusToken, RadiusValue, ShadowToken, SpacingToken,
    TokenId,
};

use super::{Theme, ThemeMode};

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

/// 按标准 CSS 自定义属性名反查对应的 ZenUI 语义 [`ColorToken`]（若匹配）。
#[must_use]
pub fn color_token_from_css_var(var_name: &str) -> Option<ColorToken> {
    match var_name {
        "--color-background" => Some(ColorToken::Background),
        "--color-surface" => Some(ColorToken::Surface),
        "--color-foreground" => Some(ColorToken::Foreground),
        "--color-muted" => Some(ColorToken::Muted),
        "--color-muted-hover" => Some(ColorToken::MutedHover),
        "--color-muted-pressed" => Some(ColorToken::MutedPressed),
        "--color-muted-foreground" => Some(ColorToken::MutedForeground),
        "--color-disabled-foreground" => Some(ColorToken::DisabledForeground),
        "--color-border" => Some(ColorToken::Border),
        "--color-input" => Some(ColorToken::Input),
        "--color-primary" => Some(ColorToken::Primary),
        "--color-primary-hover" => Some(ColorToken::PrimaryHover),
        "--color-primary-pressed" => Some(ColorToken::PrimaryPressed),
        "--color-primary-foreground" => Some(ColorToken::PrimaryForeground),
        "--color-destructive" => Some(ColorToken::Destructive),
        "--color-destructive-hover" => Some(ColorToken::DestructiveHover),
        "--color-destructive-foreground" => Some(ColorToken::DestructiveForeground),
        "--color-ring" => Some(ColorToken::Ring),
        "--color-ring-border" => Some(ColorToken::RingBorder),
        "--color-overlay" => Some(ColorToken::Overlay),
        "--color-shadow" => Some(ColorToken::Shadow),
        "--color-success" => Some(ColorToken::Success),
        "--color-warning" => Some(ColorToken::Warning),
        "--color-info" => Some(ColorToken::Info),
        "--color-card" => Some(ColorToken::Card),
        "--color-card-foreground" => Some(ColorToken::CardForeground),
        "--color-popover" => Some(ColorToken::Popover),
        "--color-popover-foreground" => Some(ColorToken::PopoverForeground),
        "--color-secondary" => Some(ColorToken::Secondary),
        "--color-secondary-foreground" => Some(ColorToken::SecondaryForeground),
        "--color-accent" => Some(ColorToken::Accent),
        "--color-accent-foreground" => Some(ColorToken::AccentForeground),
        "--color-chart-1" => Some(ColorToken::Chart1),
        "--color-chart-2" => Some(ColorToken::Chart2),
        "--color-chart-3" => Some(ColorToken::Chart3),
        "--color-chart-4" => Some(ColorToken::Chart4),
        "--color-chart-5" => Some(ColorToken::Chart5),
        "--color-sidebar" => Some(ColorToken::Sidebar),
        "--color-sidebar-foreground" => Some(ColorToken::SidebarForeground),
        "--color-sidebar-primary" => Some(ColorToken::SidebarPrimary),
        "--color-sidebar-primary-foreground" => Some(ColorToken::SidebarPrimaryForeground),
        "--color-sidebar-accent" => Some(ColorToken::SidebarAccent),
        "--color-sidebar-accent-foreground" => Some(ColorToken::SidebarAccentForeground),
        "--color-sidebar-border" => Some(ColorToken::SidebarBorder),
        "--color-sidebar-ring" => Some(ColorToken::SidebarRing),
        "--color-surface-foreground" => Some(ColorToken::SurfaceForeground),
        "--color-code" => Some(ColorToken::Code),
        "--color-code-foreground" => Some(ColorToken::CodeForeground),
        "--color-code-highlight" => Some(ColorToken::CodeHighlight),
        "--color-code-number" => Some(ColorToken::CodeNumber),
        "--color-selection" => Some(ColorToken::Selection),
        "--color-selection-foreground" => Some(ColorToken::SelectionForeground),
        _ => None,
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

static CACHED_LIGHT_THEME_VARS: OnceLock<(Theme, Arc<ThemeVars>)> = OnceLock::new();
static CACHED_DARK_THEME_VARS: OnceLock<(Theme, Arc<ThemeVars>)> = OnceLock::new();

impl Theme {
    /// 返回与本主题对应的共享 [`ThemeVars`]；未修改的内建浅色/深色主题零分配复用全局预编译缓存。
    #[must_use]
    pub fn to_cascade_theme_vars_cached(&self) -> Arc<ThemeVars> {
        match self.mode() {
            ThemeMode::Light => {
                let (canonical, vars) = CACHED_LIGHT_THEME_VARS.get_or_init(|| {
                    let t = Self::light();
                    let v = Arc::new(t.to_cascade_theme_vars());
                    (t, v)
                });
                if self == canonical {
                    return Arc::clone(vars);
                }
            }
            ThemeMode::Dark => {
                let (canonical, vars) = CACHED_DARK_THEME_VARS.get_or_init(|| {
                    let t = Self::dark();
                    let v = Arc::new(t.to_cascade_theme_vars());
                    (t, v)
                });
                if self == canonical {
                    return Arc::clone(vars);
                }
            }
            ThemeMode::HighContrast | ThemeMode::Custom => {}
        }
        Arc::new(self.to_cascade_theme_vars())
    }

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

    /// 将本主题的语义色、基础公共令牌与显式覆盖的设计令牌写入已有 [`ThemeVars`]（覆盖同名变量）。
    ///
    /// - 全部已填值的 [`ColorToken`] 写入 `--color-<slug>`；
    /// - 仅对自定义主题或相对内建默认值显式修改的非颜色令牌（圆角、字号、字重、行高、字距、阴影、
    ///   步进间距 `space.1`、标准过渡时长与缓动）投影对应 CSS 变量，避免未修改内建主题覆盖 Tailwind 4.3.5
    ///   默认档位；
    /// - `BreakpointToken`（编译期 `@media`）、`BorderWidthToken`（字面量下沉）、Tailwind 4.3.5
    ///   编译期多层阴影工具类（`shadow-*` 按上游规则展开为 `--tw-shadow` 与 `--tw-shadow-color`；
    ///   `--shadow-sm/md/lg` 供原始 `css!`/`style="..."` `var(--shadow-*)` 消费）与完整 `theme!` API
    ///   不在 S01 主题变量重下沉范围内。
    pub fn apply_to_cascade_theme_vars(&self, vars: &mut ThemeVars) {
        let is_custom_or_modified = |id: TokenId| -> bool {
            match self.mode() {
                ThemeMode::Custom => self.get(id).is_ok(),
                _ => self
                    .get(id)
                    .ok()
                    .is_some_and(|v| v != id.descriptor().base()),
            }
        };

        if let Some(unit) = self.spacing_unit() {
            let _ = vars.insert("--spacing", unit.to_css_value());
        } else if is_custom_or_modified(TokenId::Spacing(SpacingToken::Step1))
            && let Ok(pts) = self.spacing(SpacingToken::Step1)
        {
            let _ = vars.insert("--spacing", format!("{pts}px"));
        } else {
            let _ = vars.insert("--spacing", "0.25rem");
        }
        let _ = vars.insert("--animate-spin", "spin 1s linear infinite");
        let _ = vars.insert(
            "--animate-pulse",
            "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite",
        );
        let _ = vars.insert("--animate-accordion-down", "accordion-down 0.2s ease-out");
        let _ = vars.insert("--animate-accordion-up", "accordion-up 0.2s ease-out");
        let _ = vars.insert(
            "--animate-caret-blink",
            "caret-blink 1.25s ease-out infinite",
        );
        if is_custom_or_modified(TokenId::MotionDuration(MotionDurationToken::Normal))
            && let Ok(ms) = self.motion_duration(MotionDurationToken::Normal)
        {
            let _ = vars.insert("--default-transition-duration", format!("{ms}ms"));
        } else {
            let _ = vars.insert("--default-transition-duration", "150ms");
        }
        if is_custom_or_modified(TokenId::MotionEasing(MotionEasingToken::Standard))
            && let Ok(b) = self.motion_easing(MotionEasingToken::Standard)
        {
            let _ = vars.insert(
                "--default-transition-timing-function",
                format!(
                    "cubic-bezier({}, {}, {}, {})",
                    f64::from(b.x1()) / 1000.0,
                    f64::from(b.y1()) / 1000.0,
                    f64::from(b.x2()) / 1000.0,
                    f64::from(b.y2()) / 1000.0,
                ),
            );
        } else {
            let _ = vars.insert(
                "--default-transition-timing-function",
                "cubic-bezier(0.4, 0, 0.2, 1)",
            );
        }
        for &(token, var_name) in ZENUI_COLOR_TOKENS {
            let short_name = var_name
                .strip_prefix("--color-")
                .map(|slug| format!("--{slug}"));
            if let Ok(rgba) = self.color(token) {
                let css = format_rgba_css(rgba);
                let _ = vars.insert(var_name, css.clone());
                if let Some(short) = short_name {
                    let _ = vars.insert(&short, css);
                }
            } else {
                // 不完整自定义主题缺少该语义色时显式登记缺失名，由级联在无作者覆写/回退消费时报错，
                // 既避免静默回退浅色默认值，又不影响普通作者自定义属性的 CSS IACVT 语义。
                vars.mark_missing(var_name);
                if let Some(short) = short_name {
                    vars.mark_missing(&short);
                }
            }
        }
        // 无条件发射 `--radius`（shadcn 基线 10px = 0.625rem）与全部 `--radius-*` 派生档位：
        // 未被显式覆写的档位经 `calc(var(--radius) * {0.6..2.6})` 派生，使 Rust `Theme::with_radius`
        // 与作者 CSS `:root { --radius: ... }` 均可单旋钮联动全套圆角档位。
        let format_radius = |val: RadiusValue| -> String {
            match val {
                RadiusValue::Points(pts) => format!("{pts}px"),
                RadiusValue::Full => "calc(infinity * 1px)".to_owned(),
            }
        };
        let has_base_radius = if let Ok(val) = self.radius(RadiusToken::Large) {
            let _ = vars.insert("--radius", format_radius(val));
            true
        } else {
            false
        };
        if let Ok(val) = self.radius(RadiusToken::None) {
            let _ = vars.insert("--radius-none", format_radius(val));
        }
        for (token, var_name, derived_expr) in [
            (
                RadiusToken::Small,
                "--radius-sm",
                "calc(var(--radius) * 0.6)",
            ),
            (
                RadiusToken::Medium,
                "--radius-md",
                "calc(var(--radius) * 0.8)",
            ),
            (RadiusToken::Large, "--radius-lg", "var(--radius)"),
            (
                RadiusToken::XLarge,
                "--radius-xl",
                "calc(var(--radius) * 1.4)",
            ),
            (
                RadiusToken::TwoXLarge,
                "--radius-2xl",
                "calc(var(--radius) * 1.8)",
            ),
            (
                RadiusToken::ThreeXLarge,
                "--radius-3xl",
                "calc(var(--radius) * 2.2)",
            ),
            (
                RadiusToken::FourXLarge,
                "--radius-4xl",
                "calc(var(--radius) * 2.6)",
            ),
        ] {
            if token != RadiusToken::Large
                && self.is_explicitly_overridden(TokenId::Radius(token))
                && let Ok(val) = self.radius(token)
            {
                let _ = vars.insert(var_name, format_radius(val));
            } else if has_base_radius {
                let _ = vars.insert(var_name, derived_expr);
            }
        }
        if let Ok(val) = self.radius(RadiusToken::Full) {
            let _ = vars.insert("--radius-full", format_radius(val));
        }
        if let Some(ctrl_rad) = self.control_radius() {
            let _ = vars.insert("--radius-control", format_radius(ctrl_rad));
        } else if has_base_radius {
            let _ = vars.insert("--radius-control", "var(--radius-lg)");
        }
        let _ = vars.insert(
            "--focus-ring-width",
            format!("{}px", self.focus_ring_width()),
        );
        let _ = vars.insert("--ring-width-focus", "var(--focus-ring-width)");
        for (token, var_name) in [
            (FontSizeToken::XSmall, "--text-xs"),
            (FontSizeToken::Small, "--text-sm"),
            (FontSizeToken::Base, "--text-base"),
            (FontSizeToken::Large, "--text-lg"),
            (FontSizeToken::XLarge, "--text-xl"),
            (FontSizeToken::XXLarge, "--text-2xl"),
        ] {
            if is_custom_or_modified(TokenId::FontSize(token))
                && let Ok(pts) = self.font_size(token)
            {
                let _ = vars.insert(var_name, format!("{pts}px"));
            }
        }
        for (token, var_name) in [
            (FontWeightToken::Normal, "--font-weight-normal"),
            (FontWeightToken::Medium, "--font-weight-medium"),
            (FontWeightToken::Semibold, "--font-weight-semibold"),
            (FontWeightToken::Bold, "--font-weight-bold"),
        ] {
            if is_custom_or_modified(TokenId::FontWeight(token))
                && let Ok(weight) = self.font_weight(token)
            {
                let _ = vars.insert(var_name, format!("{weight}"));
            }
        }
        for (token, var_name) in [
            (LineHeightToken::Tight, "--leading-tight"),
            (LineHeightToken::Normal, "--leading-normal"),
            (LineHeightToken::Relaxed, "--leading-relaxed"),
            (LineHeightToken::Loose, "--leading-loose"),
        ] {
            if is_custom_or_modified(TokenId::LineHeight(token))
                && let Ok(lh) = self.line_height(token)
            {
                let _ = vars.insert(var_name, format!("{}", f64::from(lh.fixed()) / 64.0));
            }
        }
        for (token, var_name) in [
            (LetterSpacingToken::Tight, "--tracking-tight"),
            (LetterSpacingToken::Normal, "--tracking-normal"),
            (LetterSpacingToken::Wide, "--tracking-wide"),
        ] {
            if is_custom_or_modified(TokenId::LetterSpacing(token))
                && let Ok(ls) = self.letter_spacing(token)
            {
                let _ = vars.insert(var_name, format!("{}em", f64::from(ls.fixed()) / 64.0));
            }
        }
        for (token, var_name) in [
            (ShadowToken::Small, "--shadow-sm"),
            (ShadowToken::Medium, "--shadow-md"),
            (ShadowToken::Large, "--shadow-lg"),
        ] {
            if is_custom_or_modified(TokenId::Shadow(token))
                && let Ok(s) = self.shadow(token)
            {
                let color_css = match self.color(s.color()) {
                    Ok(rgba) => format_rgba_css(rgba),
                    Err(_) => format!("var({})", color_token_css_var(s.color())),
                };
                let _ = vars.insert(
                    var_name,
                    format!(
                        "{}px {}px {}px {}px {color_css}",
                        s.offset_x(),
                        s.offset_y(),
                        s.blur(),
                        s.spread(),
                    ),
                );
            }
        }
        for (name, val) in self.custom_vars() {
            let _ = vars.insert(name, val.as_str());
        }
    }
}
