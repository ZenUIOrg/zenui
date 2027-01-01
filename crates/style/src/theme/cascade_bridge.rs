//! [`Theme`] 到级联引擎 [`ThemeVars`] 的永久主题桥。
//!
//! 将 ZenUI 全部语义颜色 token（`ColorToken`）映射为标准 `--color-<slug>` 与短别名 `--<slug>`，
//! 并写入单旋钮派生 `--radius` / `--radius-*` / `--radius-control`、`--focus-ring-width` /
//! `--ring-width-focus`、定点 `--spacing`、`--animate-*`、`--default-transition-*`、显式覆写的设计令牌
//! 与开放 `--*` 自定义变量；全部内建条目直接写入类型化 [`zenui_css_ir::value::CssValue`] 与预归约值，
//! 零运行期字符串复解析。

use std::sync::{Arc, OnceLock};

use zenui_css_ir::value::{CalcExpr, CssValue, ListSeparator, Unit};

use crate::cascade::ThemeVars;
use crate::cascade::theme_palette::{
    SLOT_FOCUS_RING_WIDTH, SLOT_RADIUS, SLOT_RADIUS_LG, ThemeVarMask, TypedThemeEntry,
    animate_accordion_css_value, animate_caret_blink_css_value, animate_pulse_css_value,
    animate_spin_css_value, cubic_bezier_floats_to_css_value, cubic_bezier_to_css_value,
    radius_to_calc_expr, radius_to_css_value, rgba_to_css_value, spacing_unit_to_css_value,
};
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
    /// - 全部已填值的 [`ColorToken`] 写入 `--color-<slug>` 与短别名 `--<slug>`（供 Tailwind 语义工具类与原始 CSS `var()` 共用）；
    /// - 写入基础 `--spacing`、`--radius`、派生 `--radius-*`、`--radius-control`、`--focus-ring-width`/`--ring-width-focus`、
    ///   `--animate-*`、`--default-transition-duration`、`--default-transition-timing-function` 以及开放自定义变量；
    /// - 不覆盖 Tailwind 4.3.5 调色板/字号/字重默认档位（仅在自定义或显式修改对应令牌时覆写）。
    #[must_use]
    pub fn to_cascade_theme_vars(&self) -> ThemeVars {
        let mut vars = ThemeVars::new();
        self.apply_to_cascade_theme_vars(&mut vars);
        vars
    }

    /// 将本主题的语义色、变量驱动皮肤基元、显式覆盖的设计令牌与开放 `--*` 变量写入已有 [`ThemeVars`]（覆盖同名变量）。
    ///
    /// - 全部已填值的 [`ColorToken`] 写入 `--color-<slug>` 与短别名 `--<slug>`；
    /// - 只要对应圆角 token 有值即发射单旋钮 `--radius`、派生 `--radius-*`（未被 `Theme::set` 单独钉死的档位经 `calc(var(--radius) * ...)` 派生）
    ///   与 `--radius-control`（不受 `is_custom_or_modified` 门控），并无条件发射 `--focus-ring-width`/`--ring-width-focus`；
    /// - 其余非颜色令牌（字号、字重、行高、字距、阴影、步进间距 `space.1`、标准过渡时长与缓动）仅在自定义主题或相对内建默认值显式修改时投影，
    ///   避免未修改内建主题覆盖 Tailwind 4.3.5 默认档位；最后按确定性顺序写入 [`Theme::custom_vars`]。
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
            let raw = unit.to_css_value();
            let val = spacing_unit_to_css_value(unit);
            let _ = vars.insert_typed("--spacing", raw.clone(), TypedThemeEntry::literal(raw, val));
        } else if is_custom_or_modified(TokenId::Spacing(SpacingToken::Step1))
            && let Ok(pts) = self.spacing(SpacingToken::Step1)
        {
            let raw = format!("{pts}px");
            let val = CssValue::Dimension {
                value: f64::from(pts),
                unit: Unit::Px,
            };
            let _ = vars.insert_typed("--spacing", raw.clone(), TypedThemeEntry::literal(raw, val));
        } else {
            let val = CssValue::Dimension {
                value: 0.25,
                unit: Unit::Rem,
            };
            let _ = vars.insert_typed(
                "--spacing",
                "0.25rem",
                TypedThemeEntry::literal("0.25rem", val),
            );
        }
        let _ = vars.insert_typed(
            "--animate-spin",
            "spin 1s linear infinite",
            TypedThemeEntry::literal("spin 1s linear infinite", animate_spin_css_value()),
        );
        let _ = vars.insert_typed(
            "--animate-pulse",
            "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite",
            TypedThemeEntry::literal(
                "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite",
                animate_pulse_css_value(),
            ),
        );
        let _ = vars.insert_typed(
            "--animate-accordion-down",
            "accordion-down 0.2s ease-out",
            TypedThemeEntry::literal(
                "accordion-down 0.2s ease-out",
                animate_accordion_css_value("accordion-down"),
            ),
        );
        let _ = vars.insert_typed(
            "--animate-accordion-up",
            "accordion-up 0.2s ease-out",
            TypedThemeEntry::literal(
                "accordion-up 0.2s ease-out",
                animate_accordion_css_value("accordion-up"),
            ),
        );
        let _ = vars.insert_typed(
            "--animate-caret-blink",
            "caret-blink 1.25s ease-out infinite",
            TypedThemeEntry::literal(
                "caret-blink 1.25s ease-out infinite",
                animate_caret_blink_css_value(),
            ),
        );
        if is_custom_or_modified(TokenId::MotionDuration(MotionDurationToken::Normal))
            && let Ok(ms) = self.motion_duration(MotionDurationToken::Normal)
        {
            let raw = format!("{ms}ms");
            let val = CssValue::Dimension {
                value: f64::from(ms),
                unit: Unit::Ms,
            };
            let _ = vars.insert_typed(
                "--default-transition-duration",
                raw.clone(),
                TypedThemeEntry::literal(raw, val),
            );
        } else {
            let val = CssValue::Dimension {
                value: 150.0,
                unit: Unit::Ms,
            };
            let _ = vars.insert_typed(
                "--default-transition-duration",
                "150ms",
                TypedThemeEntry::literal("150ms", val),
            );
        }
        if is_custom_or_modified(TokenId::MotionEasing(MotionEasingToken::Standard))
            && let Ok(b) = self.motion_easing(MotionEasingToken::Standard)
        {
            let raw = format!(
                "cubic-bezier({}, {}, {}, {})",
                f64::from(b.x1()) / 1000.0,
                f64::from(b.y1()) / 1000.0,
                f64::from(b.x2()) / 1000.0,
                f64::from(b.y2()) / 1000.0,
            );
            let val = cubic_bezier_to_css_value(b);
            let _ = vars.insert_typed(
                "--default-transition-timing-function",
                raw.clone(),
                TypedThemeEntry::literal(raw, val),
            );
        } else {
            let val = cubic_bezier_floats_to_css_value(0.4, 0.0, 0.2, 1.0);
            let _ = vars.insert_typed(
                "--default-transition-timing-function",
                "cubic-bezier(0.4, 0, 0.2, 1)",
                TypedThemeEntry::literal("cubic-bezier(0.4, 0, 0.2, 1)", val),
            );
        }
        for &(token, var_name) in ZENUI_COLOR_TOKENS {
            let short_name = var_name
                .strip_prefix("--color-")
                .map(|slug| format!("--{slug}"));
            if let Ok(rgba) = self.color(token) {
                let css = format_rgba_css(rgba);
                let val = rgba_to_css_value(rgba);
                let _ = vars.insert_typed(
                    var_name,
                    css.clone(),
                    TypedThemeEntry::literal(css.clone(), val.clone()),
                );
                if let Some(short) = short_name {
                    let _ =
                        vars.insert_typed(&short, css.clone(), TypedThemeEntry::literal(css, val));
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
        // 只要对应圆角 token 有值即发射 `--radius` 与全部 `--radius-*` 派生档位：
        // 未被显式覆写的档位经 `calc(var(--radius) * {0.6..2.6})` 派生，同时预归约出无 `var()` 值供 O(1) 快路径复用。
        let format_radius = |val: RadiusValue| -> String {
            match val {
                RadiusValue::Points(pts) => format!("{pts}px"),
                RadiusValue::Full => "calc(infinity * 1px)".to_owned(),
            }
        };
        let base_radius = self.radius(RadiusToken::Large).ok();
        let base_radius_raw = base_radius.map(format_radius);
        if let (Some(val), Some(raw)) = (base_radius, base_radius_raw.as_ref()) {
            let _ = vars.insert_typed(
                "--radius",
                raw.clone(),
                TypedThemeEntry::literal(raw.clone(), radius_to_css_value(val)),
            );
        }
        if let Ok(val) = self.radius(RadiusToken::None) {
            let raw = format_radius(val);
            let _ = vars.insert_typed(
                "--radius-none",
                raw.clone(),
                TypedThemeEntry::literal(raw, radius_to_css_value(val)),
            );
        }
        let dep_radius = ThemeVarMask::from_slot(SLOT_RADIUS);
        for (token, var_name, derived_expr, factor_opt) in [
            (
                RadiusToken::Small,
                "--radius-sm",
                "calc(var(--radius) * 0.6)",
                Some((0.6_f64, "0.6")),
            ),
            (
                RadiusToken::Medium,
                "--radius-md",
                "calc(var(--radius) * 0.8)",
                Some((0.8_f64, "0.8")),
            ),
            (RadiusToken::Large, "--radius-lg", "var(--radius)", None),
            (
                RadiusToken::XLarge,
                "--radius-xl",
                "calc(var(--radius) * 1.4)",
                Some((1.4_f64, "1.4")),
            ),
            (
                RadiusToken::TwoXLarge,
                "--radius-2xl",
                "calc(var(--radius) * 1.8)",
                Some((1.8_f64, "1.8")),
            ),
            (
                RadiusToken::ThreeXLarge,
                "--radius-3xl",
                "calc(var(--radius) * 2.2)",
                Some((2.2_f64, "2.2")),
            ),
            (
                RadiusToken::FourXLarge,
                "--radius-4xl",
                "calc(var(--radius) * 2.6)",
                Some((2.6_f64, "2.6")),
            ),
        ] {
            if token != RadiusToken::Large
                && self.is_derived_radius_overridden(token)
                && let Ok(val) = self.radius(token)
            {
                let raw = format_radius(val);
                let _ = vars.insert_typed(
                    var_name,
                    raw.clone(),
                    TypedThemeEntry::literal(raw, radius_to_css_value(val)),
                );
            } else if let (Some(base_val), Some(base_raw)) = (base_radius, base_radius_raw.as_ref())
            {
                let (symbolic, reduced_raw, reduced_value) = if let Some((f, f_str)) = factor_opt {
                    let sym = CssValue::Calc(CalcExpr::Mul(
                        Box::new(CalcExpr::Var {
                            name: "--radius".to_owned(),
                            fallback: None,
                            fallback_raw: None,
                        }),
                        Box::new(CalcExpr::Number(f)),
                    ));
                    let red_raw = format!("calc({base_raw} * {f_str})");
                    let red_val = CssValue::Calc(CalcExpr::Mul(
                        Box::new(radius_to_calc_expr(base_val)),
                        Box::new(CalcExpr::Number(f)),
                    ));
                    (sym, red_raw, red_val)
                } else {
                    let sym = CssValue::Var {
                        name: "--radius".to_owned(),
                        fallback: None,
                        fallback_raw: None,
                    };
                    (sym, base_raw.clone(), radius_to_css_value(base_val))
                };
                let _ = vars.insert_typed(
                    var_name,
                    derived_expr,
                    TypedThemeEntry::derived(symbolic, reduced_raw, reduced_value, dep_radius),
                );
            }
        }
        if let Ok(val) = self.radius(RadiusToken::Full) {
            let raw = format_radius(val);
            let _ = vars.insert_typed(
                "--radius-full",
                raw.clone(),
                TypedThemeEntry::literal(raw, radius_to_css_value(val)),
            );
        }
        if let Some(ctrl_rad) = self.control_radius() {
            let raw = format_radius(ctrl_rad);
            let _ = vars.insert_typed(
                "--radius-control",
                raw.clone(),
                TypedThemeEntry::literal(raw, radius_to_css_value(ctrl_rad)),
            );
        } else if let (Some(base_val), Some(base_raw)) = (base_radius, base_radius_raw.as_ref()) {
            let sym = CssValue::Var {
                name: "--radius-lg".to_owned(),
                fallback: None,
                fallback_raw: None,
            };
            let deps = dep_radius.union(ThemeVarMask::from_slot(SLOT_RADIUS_LG));
            let _ = vars.insert_typed(
                "--radius-control",
                "var(--radius-lg)",
                TypedThemeEntry::derived(
                    sym,
                    base_raw.clone(),
                    radius_to_css_value(base_val),
                    deps,
                ),
            );
        }
        let ring_px = self.focus_ring_width();
        let ring_raw = format!("{ring_px}px");
        let ring_val = CssValue::Dimension {
            value: f64::from(ring_px),
            unit: Unit::Px,
        };
        let _ = vars.insert_typed(
            "--focus-ring-width",
            ring_raw.clone(),
            TypedThemeEntry::literal(ring_raw.clone(), ring_val.clone()),
        );
        let _ = vars.insert_typed(
            "--ring-width-focus",
            "var(--focus-ring-width)",
            TypedThemeEntry::derived(
                CssValue::Var {
                    name: "--focus-ring-width".to_owned(),
                    fallback: None,
                    fallback_raw: None,
                },
                ring_raw,
                ring_val,
                ThemeVarMask::from_slot(SLOT_FOCUS_RING_WIDTH),
            ),
        );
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
                let raw = format!("{pts}px");
                let val = CssValue::Dimension {
                    value: f64::from(pts),
                    unit: Unit::Px,
                };
                let _ =
                    vars.insert_typed(var_name, raw.clone(), TypedThemeEntry::literal(raw, val));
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
                let raw = format!("{weight}");
                let val = CssValue::Number(f64::from(weight));
                let _ =
                    vars.insert_typed(var_name, raw.clone(), TypedThemeEntry::literal(raw, val));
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
                let num = f64::from(lh.fixed()) / 64.0;
                let raw = format!("{num}");
                let val = CssValue::Number(num);
                let _ =
                    vars.insert_typed(var_name, raw.clone(), TypedThemeEntry::literal(raw, val));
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
                let num = f64::from(ls.fixed()) / 64.0;
                let raw = format!("{num}em");
                let val = CssValue::Dimension {
                    value: num,
                    unit: Unit::Em,
                };
                let _ =
                    vars.insert_typed(var_name, raw.clone(), TypedThemeEntry::literal(raw, val));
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
                let px_dim = |v: i32| CssValue::Dimension {
                    value: f64::from(v),
                    unit: Unit::Px,
                };
                match self.color(s.color()) {
                    Ok(rgba) => {
                        let color_css = format_rgba_css(rgba);
                        let raw = format!(
                            "{}px {}px {}px {}px {color_css}",
                            s.offset_x(),
                            s.offset_y(),
                            s.blur(),
                            s.spread(),
                        );
                        let val = CssValue::List {
                            separator: ListSeparator::Space,
                            items: vec![
                                px_dim(s.offset_x()),
                                px_dim(s.offset_y()),
                                px_dim(s.blur()),
                                px_dim(s.spread()),
                                rgba_to_css_value(rgba),
                            ],
                        };
                        let _ = vars.insert_typed(
                            var_name,
                            raw.clone(),
                            TypedThemeEntry::literal(raw, val),
                        );
                    }
                    Err(_) => {
                        let _ = vars.insert(
                            var_name,
                            format!(
                                "{}px {}px {}px {}px var({})",
                                s.offset_x(),
                                s.offset_y(),
                                s.blur(),
                                s.spread(),
                                color_token_css_var(s.color()),
                            ),
                        );
                    }
                }
            }
        }
        for (name, val) in self.custom_vars() {
            let _ = vars.insert(name, val.as_str());
        }
    }
}
