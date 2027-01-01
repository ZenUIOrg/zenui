//! 样式表与内联声明的渲染引擎可选能力位掩码（`CapabilityFlags`）。
//!
//! 编码于 `ZCS1` / `ZCI1` 格式版本 3 的头部（`required_caps: u32`），并在解码 Phase 1
//! 按同一套规则重新计算并强制核对一致，杜绝伪造 `required_caps = 0` 绕过渲染器能力门禁。

use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::property::{CustomPropId, PropertyId, StandardProperty};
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

    /// 返回 `self` 中缺失于 `available` 的首个可选能力的可读名称与对应 Cargo feature 名（供 Layer-1/Layer-2 单源诊断）。
    #[must_use]
    pub const fn first_missing_feature(
        self,
        available: Self,
    ) -> Option<(&'static str, &'static str)> {
        let missing = self.0 & !available.0;
        if missing == 0 {
            return None;
        }
        if (missing & Self::CSS_GRID.0) != 0 {
            return Some(("CSS Grid layout", "css-grid"));
        }
        if (missing & Self::GRADIENTS.0) != 0 {
            return Some(("CSS gradients", "gradients"));
        }
        if (missing & Self::DASHED_BORDERS.0) != 0 {
            return Some(("dashed/dotted/double borders", "dashed-borders"));
        }
        if (missing & Self::MOTION.0) != 0 {
            return Some(("CSS transitions, animations and @keyframes", "motion"));
        }
        if (missing & Self::SHADOWS.0) != 0 {
            return Some(("box-shadow / text-shadow", "shadows"));
        }
        if (missing & Self::EFFECTS.0) != 0 {
            return Some((
                "filters, backdrop-filter, blend modes, clip-path and masks",
                "effects",
            ));
        }
        if (missing & Self::CSS_ATTR.0) != 0 {
            return Some(("CSS Values 5 attr()", "css-attr"));
        }
        Some(("unknown render capability", "full"))
    }
}

const _: () = assert!(CapabilityFlags::ALL_KNOWN_MASK < u8::MAX as u32);

/// 当前目标依赖图中是否启用了由 `zenui-render` 激活的 Layer-1 编译期渲染能力断言。
pub const ENFORCE_RENDER_CAPS: bool = cfg!(feature = "enforce-render-caps");

/// 当前目标渲染器已编译开启的可选渲染能力位掩码。
///
/// 当 `enforce-render-caps` 关闭（例如未链接 `zenui-render` 的纯无头 `zenui-style` / `zenui` 测试或工具）时，
/// 视为允许全部已知 `CURRENT` 能力位；当 `zenui-render` 进入依赖图并启用 `enforce-render-caps` 时，
/// 精确反映渲染器实际编入的 `render-cap-*` 位集。
pub const COMPILED_RENDER_CAPS: CapabilityFlags = {
    if !ENFORCE_RENDER_CAPS {
        CapabilityFlags(CapabilityFlags::ALL_KNOWN_MASK)
    } else {
        let mut bits = 0u32;
        if cfg!(feature = "render-cap-css-grid") {
            bits |= CapabilityFlags::CSS_GRID.0;
        }
        if cfg!(feature = "render-cap-gradients") {
            bits |= CapabilityFlags::GRADIENTS.0;
        }
        if cfg!(feature = "render-cap-dashed-borders") {
            bits |= CapabilityFlags::DASHED_BORDERS.0;
        }
        if cfg!(feature = "render-cap-motion") {
            bits |= CapabilityFlags::MOTION.0;
        }
        if cfg!(feature = "render-cap-shadows") {
            bits |= CapabilityFlags::SHADOWS.0;
        }
        if cfg!(feature = "render-cap-effects") {
            bits |= CapabilityFlags::EFFECTS.0;
        }
        if cfg!(feature = "render-cap-css-attr") {
            bits |= CapabilityFlags::CSS_ATTR.0;
        }
        CapabilityFlags(bits)
    }
};

/// Layer-1 编译期目标渲染能力 `const` 断言（由 `zenui-macro` 在应用 crate 展开处发射）。
///
/// 当目标依赖图包含 `zenui-render`（`enforce-render-caps` 为真）且静态样式引用了未编入的能力位时，
/// 在编译期以明确指出缺失 Cargo feature 的 `const` panic 立即 fail-closed。
#[doc(hidden)]
pub const fn assert_target_caps<const REQUIRED: u32>() {
    if !ENFORCE_RENDER_CAPS {
        return;
    }
    let missing = REQUIRED & !COMPILED_RENDER_CAPS.0;
    if missing != 0 {
        if (missing & CapabilityFlags::CSS_GRID.0) != 0 {
            panic!(
                "ZenUI style requires `css-grid` render capability; enable `css-grid` (or `standard`/`full` preset) on `zenui-windows` / `zenui-render`"
            );
        }
        if (missing & CapabilityFlags::GRADIENTS.0) != 0 {
            panic!(
                "ZenUI style requires `gradients` render capability; enable `gradients` (or `standard`/`full` preset) on `zenui-windows` / `zenui-render`"
            );
        }
        if (missing & CapabilityFlags::DASHED_BORDERS.0) != 0 {
            panic!(
                "ZenUI style requires `dashed-borders` render capability; enable `dashed-borders` (or `standard`/`full` preset) on `zenui-windows` / `zenui-render`"
            );
        }
        if (missing & CapabilityFlags::MOTION.0) != 0 {
            panic!(
                "ZenUI style requires `motion` render capability; enable `motion` (or `standard`/`full` preset) on `zenui-windows` / `zenui-render`"
            );
        }
        if (missing & CapabilityFlags::SHADOWS.0) != 0 {
            panic!(
                "ZenUI style requires `shadows` render capability; enable `shadows` (or `standard`/`full` preset) on `zenui-windows` / `zenui-render`"
            );
        }
        if (missing & CapabilityFlags::EFFECTS.0) != 0 {
            panic!(
                "ZenUI style requires `effects` render capability; enable `effects` (or `standard`/`full` preset) on `zenui-windows` / `zenui-render`"
            );
        }
        if (missing & CapabilityFlags::CSS_ATTR.0) != 0 {
            panic!(
                "ZenUI style requires `css-attr` render capability; enable `css-attr` (or `standard`/`full` preset) on `zenui-windows` / `zenui-render`"
            );
        }
        panic!(
            "ZenUI style requires an unknown render capability bit; enable `full` preset on `zenui-windows` / `zenui-render`"
        );
    }
}

enum SliceFrame<'a> {
    Val(&'a CssValue),
    Slice(&'a [CssValue]),
}

/// 迭代检查 `CssValue` 中是否出现渐变函数调用（`O(depth)` 切片游标栈，零调用栈递归）。
pub(crate) fn css_value_contains_gradient(root: &CssValue) -> bool {
    let mut stack = vec![SliceFrame::Val(root)];
    while let Some(frame) = stack.pop() {
        let cur = match frame {
            SliceFrame::Val(v) => v,
            SliceFrame::Slice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(SliceFrame::Slice(rest));
                    }
                    first
                } else {
                    continue;
                }
            }
        };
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
                if !args.is_empty() {
                    stack.push(SliceFrame::Slice(args));
                }
            }
            CssValue::List { items, .. } if !items.is_empty() => {
                stack.push(SliceFrame::Slice(items));
            }
            CssValue::Var {
                fallback: Some(fb), ..
            } => stack.push(SliceFrame::Val(fb)),
            CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                stack.push(SliceFrame::Val(inner));
            }
            _ => {}
        }
    }
    false
}

/// 迭代检查 `CssValue` 中是否出现 `dashed` / `dotted` / `double` 边框/轮廓样式关键字（`O(depth)` 切片游标栈）。
pub(crate) fn css_value_contains_dashed_border_style(root: &CssValue) -> bool {
    let mut stack = vec![SliceFrame::Val(root)];
    while let Some(frame) = stack.pop() {
        let cur = match frame {
            SliceFrame::Val(v) => v,
            SliceFrame::Slice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(SliceFrame::Slice(rest));
                    }
                    first
                } else {
                    continue;
                }
            }
        };
        match cur {
            CssValue::Ident(s)
                if s.eq_ignore_ascii_case("dashed")
                    || s.eq_ignore_ascii_case("dotted")
                    || s.eq_ignore_ascii_case("double") =>
            {
                return true;
            }
            CssValue::List { items, .. } if !items.is_empty() => {
                stack.push(SliceFrame::Slice(items));
            }
            CssValue::Var {
                fallback: Some(fb), ..
            } => stack.push(SliceFrame::Val(fb)),
            _ => {}
        }
    }
    false
}

/// 迭代检查 `display` 值（含单值、`block grid`/`grid block` 双关键字与 `var()` 回退）是否启用 CSS Grid（`O(depth)` 切片游标栈）。
pub(crate) fn css_value_contains_grid_display(root: &CssValue) -> bool {
    let mut stack = vec![SliceFrame::Val(root)];
    while let Some(frame) = stack.pop() {
        let cur = match frame {
            SliceFrame::Val(v) => v,
            SliceFrame::Slice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(SliceFrame::Slice(rest));
                    }
                    first
                } else {
                    continue;
                }
            }
        };
        match cur {
            CssValue::Ident(s)
                if s.eq_ignore_ascii_case("grid") || s.eq_ignore_ascii_case("inline-grid") =>
            {
                return true;
            }
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } if !items.is_empty() => {
                stack.push(SliceFrame::Slice(items));
            }
            CssValue::Var {
                fallback: Some(fb), ..
            } => stack.push(SliceFrame::Val(fb)),
            _ => {}
        }
    }
    false
}

fn is_single_none_or_normal(mut val: &CssValue, normal_is_noop: bool) -> bool {
    loop {
        match val {
            CssValue::Ident(s) => {
                return s.eq_ignore_ascii_case("none")
                    || (normal_is_noop && s.eq_ignore_ascii_case("normal"));
            }
            CssValue::Wide(_) => return true,
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } if items.len() == 1 => {
                val = &items[0];
            }
            _ => return false,
        }
    }
}

/// 能力判定所需的四类 AST 谓词种类。
#[derive(Clone, Copy)]
pub(crate) enum CapPredicate {
    Attr,
    Gradient,
    DashedBorderStyle,
    GridDisplay,
}

/// 按标准属性与谓词查询闭包计算单条声明所需的可选引擎能力掩码（编码端与解码端缓存路径共享的唯一事实源）。
pub(crate) fn required_caps_for_standard_with(
    prop: StandardProperty,
    value: &CssValue,
    mut query: impl FnMut(CapPredicate) -> bool,
) -> CapabilityFlags {
    use StandardProperty as P;
    let mut bits = 0u32;

    if query(CapPredicate::Attr) {
        bits |= CapabilityFlags::CSS_ATTR.0;
    }

    match prop {
        P::Display => {
            if query(CapPredicate::GridDisplay) {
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
            if query(CapPredicate::Gradient) {
                bits |= CapabilityFlags::GRADIENTS.0;
            }
        }
        P::BorderStyle
        | P::BorderTopStyle
        | P::BorderRightStyle
        | P::BorderBottomStyle
        | P::BorderLeftStyle
        | P::BorderInlineStyle
        | P::BorderBlockStyle
        | P::BorderInlineStartStyle
        | P::BorderInlineEndStyle
        | P::BorderBlockStartStyle
        | P::BorderBlockEndStyle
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
            if query(CapPredicate::DashedBorderStyle) {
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
        | P::MaskMode
        | P::MaskType => {
            if !is_single_none_or_normal(value, false) {
                bits |= CapabilityFlags::EFFECTS.0;
            }
            if matches!(prop, P::Mask | P::MaskImage) && query(CapPredicate::Gradient) {
                bits |= CapabilityFlags::GRADIENTS.0;
            }
        }
        _ => {}
    }

    CapabilityFlags(bits)
}

/// 按标准属性与结构化值计算单条声明所需的可选引擎能力掩码。
pub(crate) fn required_caps_for_standard_parts(
    prop: StandardProperty,
    value: &CssValue,
) -> CapabilityFlags {
    required_caps_for_standard_with(prop, value, |pred| match pred {
        CapPredicate::Attr => css_value_contains_attr(value),
        CapPredicate::Gradient => css_value_contains_gradient(value),
        CapPredicate::DashedBorderStyle => css_value_contains_dashed_border_style(value),
        CapPredicate::GridDisplay => css_value_contains_grid_display(value),
    })
}

/// 计算 `@property` 的 `initial-value` 声明携带的可选引擎能力掩码（如 `<image>` 渐变初始值）。
pub(crate) fn required_caps_for_property_initial_value(
    initial_value: Option<&str>,
) -> CapabilityFlags {
    let Some(raw) = initial_value else {
        return CapabilityFlags::NONE;
    };
    let Ok(val) = zenui_css_value_parse::value::parse_value(raw) else {
        return CapabilityFlags::NONE;
    };
    let mut bits = 0u32;
    if css_value_contains_attr(&val) {
        bits |= CapabilityFlags::CSS_ATTR.0;
    }
    if css_value_contains_gradient(&val) {
        bits |= CapabilityFlags::GRADIENTS.0;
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

/// 按主题默认值原文计算可选引擎能力掩码（检测 `theme_defaults` 中携带的 `attr(...)` 引用）。
pub(crate) fn required_caps_for_theme_default(raw: &str) -> CapabilityFlags {
    if super::resolve_var::has_real_attr_token(raw) {
        CapabilityFlags::CSS_ATTR
    } else {
        CapabilityFlags::NONE
    }
}

/// 计算整张已编译样式表（规则、`@property` 初始值、`@keyframes` 与主题默认值）所需的可选引擎能力掩码。
pub(crate) fn required_caps_for_sheet_parts(
    rules: &[CompiledRule],
    properties: &[super::sheet::CompiledPropertyRule],
    keyframes: &[KeyframesDef],
    theme_defaults: &[(CustomPropId, Arc<str>)],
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
    for prop in properties {
        caps = caps.union(required_caps_for_property_initial_value(
            prop.prop.initial_value.as_deref(),
        ));
    }
    for rule in rules {
        for &decl in rule.decls.iter() {
            caps = caps.union(required_caps_for_decl(decl));
        }
    }
    for (_, raw) in theme_defaults {
        caps = caps.union(required_caps_for_theme_default(raw));
    }
    caps
}
