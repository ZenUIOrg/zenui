//! 主题变量类型化槽位掩码（`ThemeVarMask`）与内置 `Theme` 零解析 `CssValue` 构造辅助。
//!
//! 将 ZenUI 全部 145 个内置主题 CSS 自定义属性（52 组 `--color-*` + 52 组短别名 `--*` + 41 组
//! 间距/圆角/焦点环/动效/排版/阴影变量）无歧义映射至 192-bit 位集 `[u64; 3]`：
//! - `Theme::apply_to_cascade_theme_vars` 直接写入类型化 [`CssValue`] 与预归约值，彻底消除
//!   `"rgb(...)"` / `"calc(...)"` 运行期重词法化与复解析；
//! - `Inherited` 沿树传播 `overridden_theme_vars: ThemeVarMask` 与来源 `theme_vars_id`，使任意未覆写
//!   主题变量在整棵子树上保持 O(1) 零分配快路径，同时对 `:root { --radius: 0px }` 与子树局部变量覆写
//!   维持 100% W3C 精确传播。

use zenui_css_ir::value::{CalcConst, CalcExpr, CssColor, CssValue, ListSeparator, Unit};

use crate::theme::color_token_from_css_var;
use crate::token::{ColorToken, CubicBezier, RadiusValue, SpacingLengthUnit, SpacingUnit};

/// 内置主题 CSS 自定义属性总槽位数（52×2 颜色 + 41 非颜色 = 145 ≤ 192）。
pub(crate) const THEME_VAR_SLOT_COUNT: usize = 145;

const _: () = assert!(THEME_VAR_SLOT_COUNT <= 192);

/// `--spacing` 槽位号。
pub(crate) const SLOT_SPACING: u8 = 104;
/// `--radius` 槽位号。
pub(crate) const SLOT_RADIUS: u8 = 105;
/// `--radius-lg` 槽位号。
pub(crate) const SLOT_RADIUS_LG: u8 = 109;
/// `--focus-ring-width` 槽位号。
pub(crate) const SLOT_FOCUS_RING_WIDTH: u8 = 116;

/// 192-bit 内置主题变量位掩码（24 字节，`Copy + Eq + Hash`），1:1 精确追踪全部 145 个内置主题变量。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ThemeVarMask(pub(crate) [u64; 3]);

impl ThemeVarMask {
    /// 空掩码。
    pub(crate) const EMPTY: Self = Self([0; 3]);

    /// 构造仅包含单个槽位的掩码。
    #[inline]
    pub(crate) const fn from_slot(slot: u8) -> Self {
        let idx = slot as usize;
        let mut bits = [0u64; 3];
        if idx < 192 {
            bits[idx / 64] = 1u64 << (idx % 64);
        }
        Self(bits)
    }

    /// 按位插入槽位。
    #[inline]
    pub(crate) fn insert(&mut self, slot: u8) {
        let idx = slot as usize;
        if idx < 192 {
            self.0[idx / 64] |= 1u64 << (idx % 64);
        }
    }

    /// 按位并集。
    #[inline]
    pub(crate) const fn union(self, other: Self) -> Self {
        Self([
            self.0[0] | other.0[0],
            self.0[1] | other.0[1],
            self.0[2] | other.0[2],
        ])
    }

    /// 是否包含指定槽位。
    #[inline]
    pub(crate) const fn contains(self, slot: u8) -> bool {
        let idx = slot as usize;
        idx < 192 && (self.0[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    /// 两个掩码是否存在交集。
    #[cfg(any(not(feature = "runtime-css"), test))]
    #[inline]
    pub(crate) const fn intersects(self, other: Self) -> bool {
        ((self.0[0] & other.0[0]) | (self.0[1] & other.0[1]) | (self.0[2] & other.0[2])) != 0
    }

    /// 掩码是否为空。
    #[inline]
    pub(crate) const fn is_empty(self) -> bool {
        (self.0[0] | self.0[1] | self.0[2]) == 0
    }
}

/// 将任意 CSS 自定义属性名映射到内置 1:1 主题槽位（`0..145`）；非内置变量返回 `None`。
#[inline]
pub(crate) fn theme_var_slot_from_name(name: &str) -> Option<u8> {
    let rest = name.strip_prefix("--")?;
    if rest.starts_with("color-") {
        let token = color_token_from_css_var(name)?;
        return Some(color_token_slot(token));
    }
    match rest {
        "spacing" => Some(SLOT_SPACING),
        "radius" => Some(SLOT_RADIUS),
        "radius-none" => Some(106),
        "radius-sm" => Some(107),
        "radius-md" => Some(108),
        "radius-lg" => Some(SLOT_RADIUS_LG),
        "radius-xl" => Some(110),
        "radius-2xl" => Some(111),
        "radius-3xl" => Some(112),
        "radius-4xl" => Some(113),
        "radius-full" => Some(114),
        "radius-control" => Some(115),
        "focus-ring-width" => Some(SLOT_FOCUS_RING_WIDTH),
        "ring-width-focus" => Some(117),
        "animate-spin" => Some(118),
        "animate-pulse" => Some(119),
        "animate-accordion-down" => Some(120),
        "animate-accordion-up" => Some(121),
        "animate-caret-blink" => Some(122),
        "default-transition-duration" => Some(123),
        "default-transition-timing-function" => Some(124),
        "text-xs" => Some(125),
        "text-sm" => Some(126),
        "text-base" => Some(127),
        "text-lg" => Some(128),
        "text-xl" => Some(129),
        "text-2xl" => Some(130),
        "font-weight-normal" => Some(131),
        "font-weight-medium" => Some(132),
        "font-weight-semibold" => Some(133),
        "font-weight-bold" => Some(134),
        "leading-tight" => Some(135),
        "leading-normal" => Some(136),
        "leading-relaxed" => Some(137),
        "leading-loose" => Some(138),
        "tracking-tight" => Some(139),
        "tracking-normal" => Some(140),
        "tracking-wide" => Some(141),
        "shadow-sm" => Some(142),
        "shadow-md" => Some(143),
        "shadow-lg" => Some(144),
        _ => short_color_slug_token(rest).map(|tok| 52 + color_token_slot(tok)),
    }
}

const fn color_token_slot(token: ColorToken) -> u8 {
    match token {
        ColorToken::Background => 0,
        ColorToken::Surface => 1,
        ColorToken::Foreground => 2,
        ColorToken::Muted => 3,
        ColorToken::MutedHover => 4,
        ColorToken::MutedPressed => 5,
        ColorToken::MutedForeground => 6,
        ColorToken::DisabledForeground => 7,
        ColorToken::Border => 8,
        ColorToken::Input => 9,
        ColorToken::Primary => 10,
        ColorToken::PrimaryHover => 11,
        ColorToken::PrimaryPressed => 12,
        ColorToken::PrimaryForeground => 13,
        ColorToken::Destructive => 14,
        ColorToken::DestructiveHover => 15,
        ColorToken::DestructiveForeground => 16,
        ColorToken::Ring => 17,
        ColorToken::RingBorder => 18,
        ColorToken::Overlay => 19,
        ColorToken::Shadow => 20,
        ColorToken::Success => 21,
        ColorToken::Warning => 22,
        ColorToken::Info => 23,
        ColorToken::Card => 24,
        ColorToken::CardForeground => 25,
        ColorToken::Popover => 26,
        ColorToken::PopoverForeground => 27,
        ColorToken::Secondary => 28,
        ColorToken::SecondaryForeground => 29,
        ColorToken::Accent => 30,
        ColorToken::AccentForeground => 31,
        ColorToken::Chart1 => 32,
        ColorToken::Chart2 => 33,
        ColorToken::Chart3 => 34,
        ColorToken::Chart4 => 35,
        ColorToken::Chart5 => 36,
        ColorToken::Sidebar => 37,
        ColorToken::SidebarForeground => 38,
        ColorToken::SidebarPrimary => 39,
        ColorToken::SidebarPrimaryForeground => 40,
        ColorToken::SidebarAccent => 41,
        ColorToken::SidebarAccentForeground => 42,
        ColorToken::SidebarBorder => 43,
        ColorToken::SidebarRing => 44,
        ColorToken::SurfaceForeground => 45,
        ColorToken::Code => 46,
        ColorToken::CodeForeground => 47,
        ColorToken::CodeHighlight => 48,
        ColorToken::CodeNumber => 49,
        ColorToken::Selection => 50,
        ColorToken::SelectionForeground => 51,
    }
}

fn short_color_slug_token(slug: &str) -> Option<ColorToken> {
    match slug {
        "background" => Some(ColorToken::Background),
        "surface" => Some(ColorToken::Surface),
        "foreground" => Some(ColorToken::Foreground),
        "muted" => Some(ColorToken::Muted),
        "muted-hover" => Some(ColorToken::MutedHover),
        "muted-pressed" => Some(ColorToken::MutedPressed),
        "muted-foreground" => Some(ColorToken::MutedForeground),
        "disabled-foreground" => Some(ColorToken::DisabledForeground),
        "border" => Some(ColorToken::Border),
        "input" => Some(ColorToken::Input),
        "primary" => Some(ColorToken::Primary),
        "primary-hover" => Some(ColorToken::PrimaryHover),
        "primary-pressed" => Some(ColorToken::PrimaryPressed),
        "primary-foreground" => Some(ColorToken::PrimaryForeground),
        "destructive" => Some(ColorToken::Destructive),
        "destructive-hover" => Some(ColorToken::DestructiveHover),
        "destructive-foreground" => Some(ColorToken::DestructiveForeground),
        "ring" => Some(ColorToken::Ring),
        "ring-border" => Some(ColorToken::RingBorder),
        "overlay" => Some(ColorToken::Overlay),
        "shadow" => Some(ColorToken::Shadow),
        "success" => Some(ColorToken::Success),
        "warning" => Some(ColorToken::Warning),
        "info" => Some(ColorToken::Info),
        "card" => Some(ColorToken::Card),
        "card-foreground" => Some(ColorToken::CardForeground),
        "popover" => Some(ColorToken::Popover),
        "popover-foreground" => Some(ColorToken::PopoverForeground),
        "secondary" => Some(ColorToken::Secondary),
        "secondary-foreground" => Some(ColorToken::SecondaryForeground),
        "accent" => Some(ColorToken::Accent),
        "accent-foreground" => Some(ColorToken::AccentForeground),
        "chart-1" => Some(ColorToken::Chart1),
        "chart-2" => Some(ColorToken::Chart2),
        "chart-3" => Some(ColorToken::Chart3),
        "chart-4" => Some(ColorToken::Chart4),
        "chart-5" => Some(ColorToken::Chart5),
        "sidebar" => Some(ColorToken::Sidebar),
        "sidebar-foreground" => Some(ColorToken::SidebarForeground),
        "sidebar-primary" => Some(ColorToken::SidebarPrimary),
        "sidebar-primary-foreground" => Some(ColorToken::SidebarPrimaryForeground),
        "sidebar-accent" => Some(ColorToken::SidebarAccent),
        "sidebar-accent-foreground" => Some(ColorToken::SidebarAccentForeground),
        "sidebar-border" => Some(ColorToken::SidebarBorder),
        "sidebar-ring" => Some(ColorToken::SidebarRing),
        "surface-foreground" => Some(ColorToken::SurfaceForeground),
        "code" => Some(ColorToken::Code),
        "code-foreground" => Some(ColorToken::CodeForeground),
        "code-highlight" => Some(ColorToken::CodeHighlight),
        "code-number" => Some(ColorToken::CodeNumber),
        "selection" => Some(ColorToken::Selection),
        "selection-foreground" => Some(ColorToken::SelectionForeground),
        _ => None,
    }
}

/// 主题变量的类型化值与预归约缓存条目。
#[derive(Clone, Debug)]
pub(crate) struct TypedThemeEntry {
    /// 原始符号 [`CssValue`]（含 `var(--radius)` 等引用，供 `:root` 或 `ThemeVars::insert`
    /// 覆写上游依赖变量时动态求值，绝不因上游覆写而被丢弃）。
    #[cfg_attr(feature = "runtime-css", allow(dead_code))]
    pub(crate) symbolic: CssValue,
    /// `:root` 与主题表未覆写上游依赖变量时的预归约 `(CSS文本, 无var() CssValue)` 缓存；
    /// 一旦上游依赖被 `ThemeVars::insert` / `insert_typed` 改写即置为 `None`，触发动态重算。
    pub(crate) reduced: Option<(String, CssValue)>,
    /// 影响本条预归约结果的上游主题变量位掩码（不含自身，如 `--radius-sm` 依赖 `SLOT_RADIUS`）。
    pub(crate) deps: ThemeVarMask,
}

impl TypedThemeEntry {
    /// 构造无上游变量依赖的纯字面量类型化主题条目。
    pub(crate) fn literal(raw: impl Into<String>, value: CssValue) -> Self {
        let raw = raw.into();
        Self {
            symbolic: value.clone(),
            reduced: Some((raw, value)),
            deps: ThemeVarMask::EMPTY,
        }
    }

    /// 构造依赖上游主题变量（如 `--radius` / `--focus-ring-width`）的预归约条目。
    pub(crate) fn derived(
        symbolic: CssValue,
        reduced_raw: String,
        reduced_value: CssValue,
        deps: ThemeVarMask,
    ) -> Self {
        Self {
            symbolic,
            reduced: Some((reduced_raw, reduced_value)),
            deps,
        }
    }

    /// 读取有效预归约文本与无 `var()` `CssValue`。
    #[inline]
    pub(crate) fn reduced_pair(&self) -> Option<(&str, &CssValue)> {
        self.reduced.as_ref().map(|(r, v)| (r.as_str(), v))
    }
}

/// 将 RGBA 字节直接构造为与 `parse_value("rgb(...)")` 完全同构的 [`CssValue::Color`]。
pub(crate) fn rgba_to_css_value(rgba: [u8; 4]) -> CssValue {
    let [r, g, b, a] = rgba;
    CssValue::Color(CssColor::Rgb {
        r: Box::new(CssValue::Number(f64::from(r))),
        g: Box::new(CssValue::Number(f64::from(g))),
        b: Box::new(CssValue::Number(f64::from(b))),
        alpha: (a != 255).then(|| Box::new(CssValue::Number(f64::from(a) / 255.0))),
    })
}

/// 将 [`RadiusValue`] 直接构造为与 `format_radius` 同构的 [`CssValue`]。
pub(crate) fn radius_to_css_value(val: RadiusValue) -> CssValue {
    match val {
        RadiusValue::Points(pts) => CssValue::Dimension {
            value: f64::from(pts),
            unit: Unit::Px,
        },
        RadiusValue::Full => CssValue::Calc(CalcExpr::Mul(
            Box::new(CalcExpr::Const(CalcConst::Infinity)),
            Box::new(CalcExpr::Dimension {
                value: 1.0,
                unit: Unit::Px,
            }),
        )),
    }
}

/// 将 [`RadiusValue`] 转为 `CalcExpr` 以便嵌入 `calc(base * factor)` 预归约表达式。
pub(crate) fn radius_to_calc_expr(val: RadiusValue) -> CalcExpr {
    match val {
        RadiusValue::Points(pts) => CalcExpr::Dimension {
            value: f64::from(pts),
            unit: Unit::Px,
        },
        RadiusValue::Full => CalcExpr::Mul(
            Box::new(CalcExpr::Const(CalcConst::Infinity)),
            Box::new(CalcExpr::Dimension {
                value: 1.0,
                unit: Unit::Px,
            }),
        ),
    }
}

/// 将 [`SpacingUnit`] 直接构造为精确 [`CssValue::Dimension`]。
pub(crate) fn spacing_unit_to_css_value(unit: SpacingUnit) -> CssValue {
    let css_unit = match unit.unit() {
        SpacingLengthUnit::Rem => Unit::Rem,
        SpacingLengthUnit::Px => Unit::Px,
    };
    CssValue::Dimension {
        value: f64::from(unit.q64()) / 64.0,
        unit: css_unit,
    }
}

/// 将 [`CubicBezier`] 构造为 `cubic-bezier(x1, y1, x2, y2)` [`CssValue::Function`]。
pub(crate) fn cubic_bezier_to_css_value(b: CubicBezier) -> CssValue {
    cubic_bezier_floats_to_css_value(
        f64::from(b.x1()) / 1000.0,
        f64::from(b.y1()) / 1000.0,
        f64::from(b.x2()) / 1000.0,
        f64::from(b.y2()) / 1000.0,
    )
}

/// 将四个 `f64` 控制点构造为 `cubic-bezier(...)` [`CssValue::Function`]。
pub(crate) fn cubic_bezier_floats_to_css_value(x1: f64, y1: f64, x2: f64, y2: f64) -> CssValue {
    CssValue::Function {
        name: "cubic-bezier".to_owned(),
        args: vec![
            CssValue::Number(x1),
            CssValue::Number(y1),
            CssValue::Number(x2),
            CssValue::Number(y2),
        ],
    }
}

/// 内置 `--animate-spin` 的类型化 [`CssValue`]。
pub(crate) fn animate_spin_css_value() -> CssValue {
    CssValue::List {
        separator: ListSeparator::Space,
        items: vec![
            CssValue::Ident("spin".to_owned()),
            CssValue::Dimension {
                value: 1.0,
                unit: Unit::S,
            },
            CssValue::Ident("linear".to_owned()),
            CssValue::Ident("infinite".to_owned()),
        ],
    }
}

/// 内置 `--animate-pulse` 的类型化 [`CssValue`]。
pub(crate) fn animate_pulse_css_value() -> CssValue {
    CssValue::List {
        separator: ListSeparator::Space,
        items: vec![
            CssValue::Ident("pulse".to_owned()),
            CssValue::Dimension {
                value: 2.0,
                unit: Unit::S,
            },
            cubic_bezier_floats_to_css_value(0.4, 0.0, 0.6, 1.0),
            CssValue::Ident("infinite".to_owned()),
        ],
    }
}

/// 内置 `--animate-accordion-down` / `--animate-accordion-up` 的类型化 [`CssValue`]。
pub(crate) fn animate_accordion_css_value(name: &str) -> CssValue {
    CssValue::List {
        separator: ListSeparator::Space,
        items: vec![
            CssValue::Ident(name.to_owned()),
            CssValue::Dimension {
                value: 0.2,
                unit: Unit::S,
            },
            CssValue::Ident("ease-out".to_owned()),
        ],
    }
}

/// 内置 `--animate-caret-blink` 的类型化 [`CssValue`]。
pub(crate) fn animate_caret_blink_css_value() -> CssValue {
    CssValue::List {
        separator: ListSeparator::Space,
        items: vec![
            CssValue::Ident("caret-blink".to_owned()),
            CssValue::Dimension {
                value: 1.25,
                unit: Unit::S,
            },
            CssValue::Ident("ease-out".to_owned()),
            CssValue::Ident("infinite".to_owned()),
        ],
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::theme::ZENUI_COLOR_TOKENS;

    #[test]
    fn all_145_builtin_theme_var_slots_are_unique_and_in_bounds() {
        let mut seen = HashSet::new();
        for &(_tok, full_name) in ZENUI_COLOR_TOKENS {
            let full_slot = theme_var_slot_from_name(full_name).expect(full_name);
            assert!(usize::from(full_slot) < THEME_VAR_SLOT_COUNT);
            assert!(seen.insert(full_slot), "duplicate slot for {full_name}");

            let short = format!("--{}", full_name.strip_prefix("--color-").unwrap());
            let short_slot = theme_var_slot_from_name(&short).expect(&short);
            assert!(usize::from(short_slot) < THEME_VAR_SLOT_COUNT);
            assert!(seen.insert(short_slot), "duplicate slot for {short}");
        }
        let non_color = [
            "--spacing",
            "--radius",
            "--radius-none",
            "--radius-sm",
            "--radius-md",
            "--radius-lg",
            "--radius-xl",
            "--radius-2xl",
            "--radius-3xl",
            "--radius-4xl",
            "--radius-full",
            "--radius-control",
            "--focus-ring-width",
            "--ring-width-focus",
            "--animate-spin",
            "--animate-pulse",
            "--animate-accordion-down",
            "--animate-accordion-up",
            "--animate-caret-blink",
            "--default-transition-duration",
            "--default-transition-timing-function",
            "--text-xs",
            "--text-sm",
            "--text-base",
            "--text-lg",
            "--text-xl",
            "--text-2xl",
            "--font-weight-normal",
            "--font-weight-medium",
            "--font-weight-semibold",
            "--font-weight-bold",
            "--leading-tight",
            "--leading-normal",
            "--leading-relaxed",
            "--leading-loose",
            "--tracking-tight",
            "--tracking-normal",
            "--tracking-wide",
            "--shadow-sm",
            "--shadow-md",
            "--shadow-lg",
        ];
        for name in non_color {
            let slot = theme_var_slot_from_name(name).expect(name);
            assert!(usize::from(slot) < THEME_VAR_SLOT_COUNT);
            assert!(seen.insert(slot), "duplicate slot for {name}");
        }
        assert_eq!(seen.len(), THEME_VAR_SLOT_COUNT);
        assert_eq!(theme_var_slot_from_name("--custom-brand"), None);
    }

    #[test]
    fn theme_var_mask_set_union_and_intersects_cover_all_three_words() {
        let mut mask = ThemeVarMask::EMPTY;
        for slot in [0u8, 63, 64, 105, 127, 128, 144] {
            assert!(!mask.contains(slot));
            mask.insert(slot);
            assert!(mask.contains(slot));
            assert!(mask.intersects(ThemeVarMask::from_slot(slot)));
        }
        assert!(!mask.contains(1));
        assert!(!mask.intersects(ThemeVarMask::from_slot(1)));
        let other = ThemeVarMask::from_slot(105).union(ThemeVarMask::from_slot(144));
        assert!(mask.intersects(other));
    }
}
