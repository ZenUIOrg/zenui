//! 样式表与内联声明的渲染引擎可选能力位掩码（`CapabilityFlags`）。
//!
//! 编码于 `ZCS1` / `ZCI1` 格式版本 3 的头部（`required_caps: u32`），并在解码 Phase 1
//! 按同一套规则重新计算并强制核对一致，杜绝伪造 `required_caps = 0` 绕过渲染器能力门禁。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::property::{PropertyId, StandardProperty};
#[cfg(any(feature = "runtime-css", feature = "blob-encode", test))]
use super::sheet::{CompiledRule, KeyframesDef};
use super::value::{Decl, Value, css_value_contains_attr};

/// 样式表或内联声明依赖的可选渲染引擎能力位掩码。
///
/// 由宏编码期与解码器单源计算，供 Phase 4 编译期 `const` 断言与渲染期 `O(1)`
/// 闭默认握手复用；未知保留位在解码阶段直接拒绝。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CapabilityFlags(pub u32);

impl CapabilityFlags {
    /// 不依赖任何可选引擎能力。
    pub const NONE: Self = Self(0);
    /// CSS Grid 布局（`display: grid | inline-grid`、`grid-*`）。
    pub const CSS_GRID: Self = Self(1 << 0);
    /// CSS 渐变图像（`linear-gradient` / `radial-gradient` / `conic-gradient`）。
    pub const GRADIENTS: Self = Self(1 << 1);
    /// 虚线/点线/双线边框或轮廓（`dashed` / `dotted` / `double`）。
    pub const DASHED_BORDERS: Self = Self(1 << 2);
    /// 过渡、动画与 `@keyframes`。
    pub const MOTION: Self = Self(1 << 3);
    /// 盒阴影或文本阴影（`box-shadow` / `text-shadow`）。
    pub const SHADOWS: Self = Self(1 << 4);
    /// 滤镜、背景滤镜、混合模式、裁剪路径与遮罩（`filter` / `backdrop-filter` / `*-blend-mode` / `clip-path` / `mask*`）。
    pub const EFFECTS: Self = Self(1 << 5);
    /// CSS Values 5 `attr(...)` 属性函数求值。
    pub const CSS_ATTR: Self = Self(1 << 6);

    /// 当前格式版本全部已知能力位的并集掩码。
    pub const ALL_KNOWN_MASK: u32 = (1 << 7) - 1;

    /// 返回底层 `u32` 位掩码。
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// 从原始 `u32` 位掩码构造；包含未知保留位时返回 `None`。
    #[must_use]
    pub const fn from_bits(bits: u32) -> Option<Self> {
        if (bits & !Self::ALL_KNOWN_MASK) != 0 {
            None
        } else {
            Some(Self(bits))
        }
    }

    /// 是否不包含任何可选能力位。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 是否包含 `other` 的全部位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 返回两个掩码的按位并集。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// 迭代检查 `CssValue` 中是否出现渐变函数调用（零调用栈递归）。
fn css_value_contains_gradient(root: &CssValue) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        match cur {
            CssValue::Function { name, args } => {
                if name.eq_ignore_ascii_case("linear-gradient")
                    || name.eq_ignore_ascii_case("radial-gradient")
                    || name.eq_ignore_ascii_case("conic-gradient")
                    || name.eq_ignore_ascii_case("repeating-linear-gradient")
                    || name.eq_ignore_ascii_case("repeating-radial-gradient")
                    || name.eq_ignore_ascii_case("repeating-conic-gradient")
                {
                    return true;
                }
                for arg in args {
                    stack.push(arg);
                }
            }
            CssValue::List { items, .. } => {
                for item in items {
                    stack.push(item);
                }
            }
            CssValue::Var {
                fallback: Some(fb), ..
            } => stack.push(fb),
            CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => stack.push(inner),
            _ => {}
        }
    }
    false
}

/// 迭代检查 `CssValue` 中是否出现 `dashed` / `dotted` / `double` 边框/轮廓样式关键字。
fn css_value_contains_dashed_border_style(root: &CssValue) -> bool {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        match cur {
            CssValue::Ident(s)
                if s.eq_ignore_ascii_case("dashed")
                    || s.eq_ignore_ascii_case("dotted")
                    || s.eq_ignore_ascii_case("double") =>
            {
                return true;
            }
            CssValue::List { items, .. } => {
                for item in items {
                    stack.push(item);
                }
            }
            CssValue::Var {
                fallback: Some(fb), ..
            } => stack.push(fb),
            _ => {}
        }
    }
    false
}

fn is_single_none_or_normal(val: &CssValue, normal_is_noop: bool) -> bool {
    match val {
        CssValue::Ident(s) => {
            s.eq_ignore_ascii_case("none") || (normal_is_noop && s.eq_ignore_ascii_case("normal"))
        }
        CssValue::Wide(_) => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } if items.len() == 1 => is_single_none_or_normal(&items[0], normal_is_noop),
        _ => false,
    }
}

/// 按标准属性与结构化值计算单条声明所需的可选引擎能力掩码（编码端与解码端唯一事实源）。
pub(crate) fn required_caps_for_standard_parts(
    prop: StandardProperty,
    value: &CssValue,
) -> CapabilityFlags {
    use StandardProperty as P;
    let mut bits = 0u32;

    if css_value_contains_attr(value) {
        bits |= CapabilityFlags::CSS_ATTR.0;
    }

    match prop {
        P::Display => {
            if matches!(
                value,
                CssValue::Ident(s)
                    if s.eq_ignore_ascii_case("grid") || s.eq_ignore_ascii_case("inline-grid")
            ) {
                bits |= CapabilityFlags::CSS_GRID.0;
            }
        }
        P::GridTemplateColumns
        | P::GridTemplateRows
        | P::GridTemplateAreas
        | P::GridTemplate
        | P::GridAutoFlow
        | P::GridAutoColumns
        | P::GridAutoRows
        | P::GridColumnStart
        | P::GridColumnEnd
        | P::GridColumn
        | P::GridRowStart
        | P::GridRowEnd
        | P::GridRow
        | P::GridArea
        | P::Grid => {
            bits |= CapabilityFlags::CSS_GRID.0;
        }
        P::Background | P::BackgroundImage => {
            if css_value_contains_gradient(value) {
                bits |= CapabilityFlags::GRADIENTS.0;
            }
        }
        P::BorderStyle
        | P::BorderTopStyle
        | P::BorderRightStyle
        | P::BorderBottomStyle
        | P::BorderLeftStyle
        | P::Border
        | P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
        | P::BorderBlock
        | P::BorderBlockStart
        | P::BorderBlockEnd
        | P::BorderInline
        | P::BorderInlineStart
        | P::BorderInlineEnd
        | P::OutlineStyle
        | P::Outline => {
            if css_value_contains_dashed_border_style(value) {
                bits |= CapabilityFlags::DASHED_BORDERS.0;
            }
        }
        P::Transition
        | P::TransitionProperty
        | P::TransitionDuration
        | P::TransitionTimingFunction
        | P::TransitionDelay
        | P::TransitionBehavior
        | P::Animation
        | P::AnimationName
        | P::AnimationDuration
        | P::AnimationTimingFunction
        | P::AnimationDelay
        | P::AnimationIterationCount
        | P::AnimationDirection
        | P::AnimationFillMode
        | P::AnimationPlayState
        | P::AnimationTimeline
        | P::AnimationRange
        | P::AnimationRangeStart
        | P::AnimationRangeEnd => {
            if !is_single_none_or_normal(value, false) {
                bits |= CapabilityFlags::MOTION.0;
            }
        }
        P::BoxShadow | P::TextShadow => {
            if !is_single_none_or_normal(value, false) {
                bits |= CapabilityFlags::SHADOWS.0;
            }
        }
        P::Filter | P::BackdropFilter | P::ClipPath => {
            if !is_single_none_or_normal(value, false) {
                bits |= CapabilityFlags::EFFECTS.0;
            }
        }
        P::MixBlendMode | P::BackgroundBlendMode => {
            if !is_single_none_or_normal(value, true) {
                bits |= CapabilityFlags::EFFECTS.0;
            }
        }
        P::Mask
        | P::MaskImage
        | P::MaskSize
        | P::MaskPosition
        | P::MaskRepeat
        | P::MaskOrigin
        | P::MaskClip
        | P::MaskComposite
        | P::MaskMode => {
            if !is_single_none_or_normal(value, false) {
                bits |= CapabilityFlags::EFFECTS.0;
            }
            if matches!(prop, P::Mask | P::MaskImage) && css_value_contains_gradient(value) {
                bits |= CapabilityFlags::GRADIENTS.0;
            }
        }
        _ => {}
    }

    CapabilityFlags(bits)
}

/// 按自定义属性值计算可选引擎能力掩码（检测自定义属性中的 `attr(...)` 引用）。
pub(crate) fn required_caps_for_custom_value(value: &CssValue) -> CapabilityFlags {
    if css_value_contains_attr(value) {
        CapabilityFlags::CSS_ATTR
    } else {
        CapabilityFlags::NONE
    }
}

/// 从已驻留的 [`Decl`] 计算所需可选引擎能力掩码。
pub(crate) fn required_caps_for_decl(decl: Decl) -> CapabilityFlags {
    match decl.property {
        PropertyId::Custom(_) => match decl.value {
            Value::CustomRaw(_) => {
                let val = decl.value.to_css_value_cow();
                required_caps_for_custom_value(&val)
            }
            _ => CapabilityFlags::NONE,
        },
        PropertyId::Standard(std_prop) => {
            let val = decl.value.to_css_value_cow();
            required_caps_for_standard_parts(std_prop, &val)
        }
    }
}

/// 计算整张已编译样式表（规则 + `@keyframes`）所需的可选引擎能力掩码。
#[cfg(any(feature = "runtime-css", feature = "blob-encode", test))]
pub(crate) fn required_caps_for_sheet_parts(
    rules: &[CompiledRule],
    keyframes: &[KeyframesDef],
) -> CapabilityFlags {
    let mut caps = if keyframes.is_empty() {
        CapabilityFlags::NONE
    } else {
        CapabilityFlags::MOTION
    };
    for kf in keyframes {
        for stop in &kf.stops {
            for &decl in stop.decls.iter() {
                caps = caps.union(required_caps_for_decl(decl));
            }
        }
    }
    for rule in rules {
        for &decl in rule.decls.iter() {
            caps = caps.union(required_caps_for_decl(decl));
        }
    }
    caps
}
