//! 滚动吸附、滚动条槽位与滚动行为的紧凑类型化计算值 IR（零堆分配、确定性 `Copy + Eq + Hash`）。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{
    as_ident_lower, is_color_value, is_length_value, is_non_negative_length_percentage, space_items,
};
use super::property::StandardProperty;

/// `scroll-snap-type` 的吸附轴。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollSnapAxis {
    /// `none`（不启用吸附）
    #[default]
    None,
    /// `x`（物理水平轴）
    X,
    /// `y`（物理垂直轴）
    Y,
    /// `block`（水平书写模式下等价于垂直轴）
    Block,
    /// `inline`（水平书写模式下等价于水平轴）
    Inline,
    /// `both`（双轴同时吸附）
    Both,
}

/// `scroll-snap-type` 的吸附严格度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollSnapStrictness {
    /// `proximity`（仅当滚动目标邻近吸附点时吸附，默认）
    #[default]
    Proximity,
    /// `mandatory`（滚动结束后必须落在某个有效吸附点上）
    Mandatory,
}

/// `scroll-snap-type` 的强类型计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScrollSnapTypeVal {
    /// 吸附轴。
    pub axis: ScrollSnapAxis,
    /// 吸附严格度（`axis == None` 时恒规范化为 `Proximity`）。
    pub strictness: ScrollSnapStrictness,
}

impl ScrollSnapTypeVal {
    /// 初始值 `none`。
    pub const NONE: Self = Self {
        axis: ScrollSnapAxis::None,
        strictness: ScrollSnapStrictness::Proximity,
    };

    /// 是否启用了至少一条吸附轴。
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self.axis, ScrollSnapAxis::None)
    }

    /// 水平书写模式下是否吸附水平轴。
    #[must_use]
    pub const fn snaps_x(self) -> bool {
        matches!(
            self.axis,
            ScrollSnapAxis::X | ScrollSnapAxis::Inline | ScrollSnapAxis::Both
        )
    }

    /// 水平书写模式下是否吸附垂直轴。
    #[must_use]
    pub const fn snaps_y(self) -> bool {
        matches!(
            self.axis,
            ScrollSnapAxis::Y | ScrollSnapAxis::Block | ScrollSnapAxis::Both
        )
    }

    /// 返回符合 CSS Scroll Snap 1 规范的最短序列化文本（省略默认 `proximity`）。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match (self.axis, self.strictness) {
            (ScrollSnapAxis::None, _) => "none",
            (ScrollSnapAxis::X, ScrollSnapStrictness::Proximity) => "x",
            (ScrollSnapAxis::X, ScrollSnapStrictness::Mandatory) => "x mandatory",
            (ScrollSnapAxis::Y, ScrollSnapStrictness::Proximity) => "y",
            (ScrollSnapAxis::Y, ScrollSnapStrictness::Mandatory) => "y mandatory",
            (ScrollSnapAxis::Block, ScrollSnapStrictness::Proximity) => "block",
            (ScrollSnapAxis::Block, ScrollSnapStrictness::Mandatory) => "block mandatory",
            (ScrollSnapAxis::Inline, ScrollSnapStrictness::Proximity) => "inline",
            (ScrollSnapAxis::Inline, ScrollSnapStrictness::Mandatory) => "inline mandatory",
            (ScrollSnapAxis::Both, ScrollSnapStrictness::Proximity) => "both",
            (ScrollSnapAxis::Both, ScrollSnapStrictness::Mandatory) => "both mandatory",
        }
    }
}

/// `scroll-snap-align` 单轴对齐关键字。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollSnapAlignAxis {
    /// `none`
    #[default]
    None,
    /// `start`
    Start,
    /// `end`
    End,
    /// `center`
    Center,
}

impl ScrollSnapAlignAxis {
    /// 返回单轴标准 CSS 关键字。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Start => "start",
            Self::End => "end",
            Self::Center => "center",
        }
    }
}

/// `scroll-snap-align` 的双轴计算值（`[block, inline]`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScrollSnapAlignVal {
    /// 块轴对齐（水平书写模式下对应垂直轴）。
    pub block: ScrollSnapAlignAxis,
    /// 行内轴对齐（水平书写模式下对应水平轴，遵循 `direction` RTL 镜像）。
    pub inline: ScrollSnapAlignAxis,
}

impl ScrollSnapAlignVal {
    /// 初始值 `none`。
    pub const NONE: Self = Self {
        block: ScrollSnapAlignAxis::None,
        inline: ScrollSnapAlignAxis::None,
    };

    /// 是否至少在一个轴上声明了有效吸附对齐。
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(
            (self.block, self.inline),
            (ScrollSnapAlignAxis::None, ScrollSnapAlignAxis::None)
        )
    }

    /// 按 CSS Scroll Snap 1 最短形式序列化（两轴相等时折叠为单值）。
    #[must_use]
    pub fn to_css_string(self) -> String {
        if self.block == self.inline {
            self.block.as_css_str().to_owned()
        } else {
            format!("{} {}", self.block.as_css_str(), self.inline.as_css_str())
        }
    }
}

/// `scroll-snap-stop` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollSnapStopVal {
    /// `normal`（允许一次惯性/大幅滚动越过该吸附点）
    #[default]
    Normal,
    /// `always`（单次滚动不得跨越此吸附点）
    Always,
}

impl ScrollSnapStopVal {
    /// 返回标准 CSS 关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Always => "always",
        }
    }
}

/// `scrollbar-gutter` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollbarGutterVal {
    /// `auto`（ZenUI 覆盖式滚动条默认不预留布局槽位）
    #[default]
    Auto,
    /// `stable`（在块轴滚动容器的行内末端稳定预留滚动条槽宽）
    Stable,
    /// `stable both-edges`（在块轴滚动容器的行内起止双端对称预留滚动条槽宽）
    StableBothEdges,
}

impl ScrollbarGutterVal {
    /// 返回标准 CSS 规范序关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Stable => "stable",
            Self::StableBothEdges => "stable both-edges",
        }
    }
}

/// `scroll-behavior` 计算值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollBehaviorVal {
    /// `auto`（瞬时跳转到目标偏移）
    #[default]
    Auto,
    /// `smooth`（程序化与导航滚动按确定性缓动曲线平滑过渡；`reduced-motion` 下自动瞬时）
    Smooth,
}

impl ScrollBehaviorVal {
    /// 返回标准 CSS 关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Smooth => "smooth",
        }
    }
}

fn value_space_items(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    }
}

/// 解析 `scroll-snap-type` 声明为强类型计算值。
pub(crate) fn parse_scroll_snap_type(value: &CssValue) -> Option<ScrollSnapTypeVal> {
    let parse_axis = |v: &CssValue| -> Option<ScrollSnapAxis> {
        let CssValue::Ident(s) = v else {
            return None;
        };
        if s.eq_ignore_ascii_case("x") {
            Some(ScrollSnapAxis::X)
        } else if s.eq_ignore_ascii_case("y") {
            Some(ScrollSnapAxis::Y)
        } else if s.eq_ignore_ascii_case("block") {
            Some(ScrollSnapAxis::Block)
        } else if s.eq_ignore_ascii_case("inline") {
            Some(ScrollSnapAxis::Inline)
        } else if s.eq_ignore_ascii_case("both") {
            Some(ScrollSnapAxis::Both)
        } else {
            None
        }
    };
    let parse_strict = |v: &CssValue| -> Option<ScrollSnapStrictness> {
        let CssValue::Ident(s) = v else {
            return None;
        };
        if s.eq_ignore_ascii_case("mandatory") {
            Some(ScrollSnapStrictness::Mandatory)
        } else if s.eq_ignore_ascii_case("proximity") {
            Some(ScrollSnapStrictness::Proximity)
        } else {
            None
        }
    };
    match value_space_items(value) {
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("none") => Some(ScrollSnapTypeVal::NONE),
        [a] => Some(ScrollSnapTypeVal {
            axis: parse_axis(a)?,
            strictness: ScrollSnapStrictness::Proximity,
        }),
        [a, s] => Some(ScrollSnapTypeVal {
            axis: parse_axis(a)?,
            strictness: parse_strict(s)?,
        }),
        _ => None,
    }
}

/// 解析 `scroll-snap-align` 声明为强类型计算值。
pub(crate) fn parse_scroll_snap_align(value: &CssValue) -> Option<ScrollSnapAlignVal> {
    let parse_kw = |v: &CssValue| -> Option<ScrollSnapAlignAxis> {
        let CssValue::Ident(s) = v else {
            return None;
        };
        if s.eq_ignore_ascii_case("none") {
            Some(ScrollSnapAlignAxis::None)
        } else if s.eq_ignore_ascii_case("start") {
            Some(ScrollSnapAlignAxis::Start)
        } else if s.eq_ignore_ascii_case("end") {
            Some(ScrollSnapAlignAxis::End)
        } else if s.eq_ignore_ascii_case("center") {
            Some(ScrollSnapAlignAxis::Center)
        } else {
            None
        }
    };
    match value_space_items(value) {
        [a] => {
            let k = parse_kw(a)?;
            Some(ScrollSnapAlignVal {
                block: k,
                inline: k,
            })
        }
        [a, b] => Some(ScrollSnapAlignVal {
            block: parse_kw(a)?,
            inline: parse_kw(b)?,
        }),
        _ => None,
    }
}

/// 解析 `scroll-snap-stop` 声明为强类型计算值。
pub(crate) fn parse_scroll_snap_stop(value: &CssValue) -> Option<ScrollSnapStopVal> {
    let CssValue::Ident(s) = value else {
        return None;
    };
    if s.eq_ignore_ascii_case("normal") {
        Some(ScrollSnapStopVal::Normal)
    } else if s.eq_ignore_ascii_case("always") {
        Some(ScrollSnapStopVal::Always)
    } else {
        None
    }
}

/// 解析 `scrollbar-gutter` 声明为强类型计算值（接受 `both-edges stable` 乱序写法并规范化）。
pub(crate) fn parse_scrollbar_gutter(value: &CssValue) -> Option<ScrollbarGutterVal> {
    match value_space_items(value) {
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("auto") => Some(ScrollbarGutterVal::Auto),
        [CssValue::Ident(s)] if s.eq_ignore_ascii_case("stable") => {
            Some(ScrollbarGutterVal::Stable)
        }
        [CssValue::Ident(a), CssValue::Ident(b)]
            if (a.eq_ignore_ascii_case("stable") && b.eq_ignore_ascii_case("both-edges"))
                || (a.eq_ignore_ascii_case("both-edges") && b.eq_ignore_ascii_case("stable")) =>
        {
            Some(ScrollbarGutterVal::StableBothEdges)
        }
        _ => None,
    }
}

/// 解析 `scroll-behavior` 声明为强类型计算值。
pub(crate) fn parse_scroll_behavior(value: &CssValue) -> Option<ScrollBehaviorVal> {
    let CssValue::Ident(s) = value else {
        return None;
    };
    if s.eq_ignore_ascii_case("auto") {
        Some(ScrollBehaviorVal::Auto)
    } else if s.eq_ignore_ascii_case("smooth") {
        Some(ScrollBehaviorVal::Smooth)
    } else {
        None
    }
}

fn scroll_unsupported_impl(
    prop_name: &str,
    raw_value: &str,
    reason: &'static str,
    suggestion: &'static str,
) -> CapabilityError {
    CapabilityError::new(
        format!("{prop_name}: {raw_value}"),
        CapabilityStatus::Unsupported { reason, suggestion },
    )
}

macro_rules! scroll_unsupported {
    ($prop:expr, $raw:expr, $reason:expr, $suggestion:expr $(,)?) => {
        scroll_unsupported_impl(
            $prop,
            $raw,
            crate::cascade::capability::cap_reason!($reason),
            crate::cascade::capability::cap_hint!($suggestion),
        )
    };
}

fn is_var(v: &CssValue) -> bool {
    matches!(v, CssValue::Var { .. })
}

fn check_scroll_lengths(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
    allow_auto: bool,
    allow_percent: bool,
    non_negative: bool,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(scroll_unsupported!(
            prop_name,
            raw_value,
            "expected a valid CSS scroll length value",
            "provide space-separated CSS lengths (e.g. `8px`, `1rem`, `0`, or `auto` for scroll-padding)",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(scroll_unsupported!(
            prop_name,
            raw_value,
            "unexpected number of length components",
            "provide a valid number of CSS length components for this scroll property",
        ));
    }
    for item in items {
        if is_var(item) {
            continue;
        }
        let ok = if allow_percent && non_negative {
            is_non_negative_length_percentage(item)
        } else {
            is_length_value(item)
        } || (allow_auto && as_ident_lower(item).as_deref() == Some("auto"));
        if !ok {
            return Err(scroll_unsupported!(
                prop_name,
                raw_value,
                if non_negative {
                    "invalid or negative scroll length component"
                } else {
                    "invalid scroll length component"
                },
                if allow_percent {
                    "use a non-negative length, percentage, `auto`, or `var(--...)`"
                } else {
                    "use a CSS length (e.g. `8px`, `-4px`, `1rem`, `0`) or `var(--...)`"
                },
            ));
        }
    }
    Ok(())
}

/// 对全部滚动行为、滚动吸附、滚动边距与滚动条样式扩展属性执行闭默认（fail-closed）值校验。
pub(super) fn check_scroll_property_value(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    use StandardProperty as P;
    let prop_name = prop.css_name();
    match prop {
        P::ScrollSnapType => {
            if parse_scroll_snap_type(value).is_some() {
                return Ok(());
            }
            if let Some(items) = space_items(value)
                && (1..=2).contains(&items.len())
                && items.iter().any(is_var)
            {
                let valid = match items {
                    [a] => is_var(a),
                    [a, b] => {
                        let a_ok = is_var(a)
                            || matches!(
                                as_ident_lower(a).as_deref(),
                                Some("x" | "y" | "block" | "inline" | "both")
                            );
                        let b_ok = is_var(b)
                            || matches!(
                                as_ident_lower(b).as_deref(),
                                Some("mandatory" | "proximity")
                            );
                        a_ok && b_ok
                    }
                    _ => false,
                };
                if valid {
                    return Ok(());
                }
            }
            Err(scroll_unsupported!(
                prop_name,
                raw_value,
                "invalid `scroll-snap-type` value",
                "use `none` or `<x|y|block|inline|both> [proximity|mandatory]`",
            ))
        }
        P::ScrollSnapAlign => {
            if parse_scroll_snap_align(value).is_some() {
                return Ok(());
            }
            if let Some(items) = space_items(value)
                && (1..=2).contains(&items.len())
                && items.iter().any(is_var)
                && items.iter().all(|i| {
                    is_var(i)
                        || matches!(
                            as_ident_lower(i).as_deref(),
                            Some("none" | "start" | "end" | "center")
                        )
                })
            {
                return Ok(());
            }
            Err(scroll_unsupported!(
                prop_name,
                raw_value,
                "invalid `scroll-snap-align` value",
                "use 1 or 2 of `none`, `start`, `end`, `center`",
            ))
        }
        P::ScrollSnapStop => {
            if parse_scroll_snap_stop(value).is_some() {
                Ok(())
            } else {
                Err(scroll_unsupported!(
                    prop_name,
                    raw_value,
                    "invalid `scroll-snap-stop` value",
                    "use `normal` or `always`",
                ))
            }
        }
        P::ScrollbarGutter => {
            if parse_scrollbar_gutter(value).is_some() {
                return Ok(());
            }
            if let Some(items) = space_items(value)
                && (1..=2).contains(&items.len())
                && items.iter().any(is_var)
                && items.iter().all(|i| {
                    is_var(i)
                        || matches!(as_ident_lower(i).as_deref(), Some("stable" | "both-edges"))
                })
            {
                return Ok(());
            }
            Err(scroll_unsupported!(
                prop_name,
                raw_value,
                "invalid `scrollbar-gutter` value",
                "use `auto`, `stable`, or `stable both-edges`",
            ))
        }
        P::ScrollBehavior => {
            if parse_scroll_behavior(value).is_some() {
                Ok(())
            } else {
                Err(scroll_unsupported!(
                    prop_name,
                    raw_value,
                    "invalid `scroll-behavior` value",
                    "use `auto` or `smooth`",
                ))
            }
        }
        P::OverscrollBehaviorX
        | P::OverscrollBehaviorY
        | P::OverscrollBehaviorInline
        | P::OverscrollBehaviorBlock => {
            if matches!(
                as_ident_lower(value).as_deref(),
                Some("auto" | "contain" | "none")
            ) {
                Ok(())
            } else {
                Err(scroll_unsupported!(
                    prop_name,
                    raw_value,
                    "invalid `overscroll-behavior` value",
                    "use `auto`, `contain`, or `none`",
                ))
            }
        }
        P::OverscrollBehavior => {
            if let Some(items) = space_items(value)
                && (1..=2).contains(&items.len())
                && items.iter().all(|i| {
                    is_var(i)
                        || matches!(
                            as_ident_lower(i).as_deref(),
                            Some("auto" | "contain" | "none")
                        )
                })
            {
                Ok(())
            } else {
                Err(scroll_unsupported!(
                    prop_name,
                    raw_value,
                    "invalid `overscroll-behavior` value",
                    "use 1 or 2 of `auto`, `contain`, `none`",
                ))
            }
        }
        P::ScrollMargin => {
            check_scroll_lengths(prop_name, value, raw_value, 4, false, false, false)
        }
        P::ScrollMarginInline | P::ScrollMarginBlock => {
            check_scroll_lengths(prop_name, value, raw_value, 2, false, false, false)
        }
        P::ScrollMarginTop
        | P::ScrollMarginRight
        | P::ScrollMarginBottom
        | P::ScrollMarginLeft
        | P::ScrollMarginInlineStart
        | P::ScrollMarginInlineEnd
        | P::ScrollMarginBlockStart
        | P::ScrollMarginBlockEnd => {
            check_scroll_lengths(prop_name, value, raw_value, 1, false, false, false)
        }
        P::ScrollPadding => check_scroll_lengths(prop_name, value, raw_value, 4, true, true, true),
        P::ScrollPaddingInline | P::ScrollPaddingBlock => {
            check_scroll_lengths(prop_name, value, raw_value, 2, true, true, true)
        }
        P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft
        | P::ScrollPaddingInlineStart
        | P::ScrollPaddingInlineEnd
        | P::ScrollPaddingBlockStart
        | P::ScrollPaddingBlockEnd => {
            check_scroll_lengths(prop_name, value, raw_value, 1, true, true, true)
        }
        P::ScrollbarColor => {
            if as_ident_lower(value).as_deref() == Some("auto") {
                return Ok(());
            }
            if let Some(items) = space_items(value)
                && items.len() == 2
                && (is_var(&items[0]) || is_color_value(&items[0]))
                && (is_var(&items[1]) || is_color_value(&items[1]))
            {
                return Ok(());
            }
            Err(scroll_unsupported!(
                prop_name,
                raw_value,
                "invalid `scrollbar-color` value",
                "use `auto` or `<thumb-color> <track-color>`",
            ))
        }
        _ => Err(scroll_unsupported!(
            prop_name,
            raw_value,
            "missing scroll property value validator",
            "register an explicit value validator for this scroll property",
        )),
    }
}
