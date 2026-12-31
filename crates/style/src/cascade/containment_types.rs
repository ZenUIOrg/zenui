//! CSS `contain`、`will-change` 与 `all` 简写的紧凑位标志与 `CURRENT` 能力校验。
//!
//! 统一作为 `zenui-style` 解析、求值、CSSOM 序列化与 `zenui-render` 消费的唯一事实源：
//! - [`ContainFlags`] 以单字节紧凑位集表达 `size | inline-size | layout | style | paint`
//!   及 `content` / `strict` 组合语义；
//! - [`WillChangeFlags`] 以单字节紧凑位集记录 CSS Will Change 1 与 Filter Effects 2
//!   定义的层叠上下文、固定定位包含块、Backdrop Root 与增量合成提示，避免渲染期重复解析文本。

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::capability::{CapabilityError, CapabilityStatus};
use super::capability_calc::{as_ident_lower, space_items};
use super::capability_props::standard_property_status;
use super::property::StandardProperty;
use super::value::extract_ident_text;

/// `will-change` 逗号列表允许的最大条目数（防病理性超长列表放大校验成本）。
const MAX_WILL_CHANGE_ITEMS: usize = 64;

/// `contain` 含 `var()` 空格列表允许的最大分段数（覆盖 Tailwind 4 组槽位与常见自定义组合）。
const MAX_CONTAIN_VAR_ITEMS: usize = 16;

/// CSS `contain` 属性的紧凑位标志（1 字节，`Copy + Eq + Hash`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ContainFlags(u8);

impl ContainFlags {
    /// `contain: none`（无任何隔离约束）。
    pub const NONE: Self = Self(0);
    /// `contain: size`（双轴尺寸隔离，忽略后代与叶子固有尺寸）。
    pub const SIZE: Self = Self(1 << 0);
    /// `contain: inline-size`（仅行内轴尺寸隔离，块轴仍随内容自适应）。
    pub const INLINE_SIZE: Self = Self(1 << 1);
    /// `contain: layout`（独立格式化上下文、层叠上下文、`absolute`/`fixed` 包含块与基线隔离）。
    pub const LAYOUT: Self = Self(1 << 2);
    /// `contain: style`（样式作用域隔离）。
    pub const STYLE: Self = Self(1 << 3);
    /// `contain: paint`（独立格式化上下文、层叠上下文、`absolute`/`fixed` 包含块与内边距盒绘制裁剪）。
    pub const PAINT: Self = Self(1 << 4);
    /// `contain: content`（等价于 `layout style paint`）。
    pub const CONTENT: Self = Self(Self::LAYOUT.0 | Self::STYLE.0 | Self::PAINT.0);
    /// `contain: strict`（等价于 `size layout style paint`）。
    pub const STRICT: Self = Self(Self::SIZE.0 | Self::LAYOUT.0 | Self::STYLE.0 | Self::PAINT.0);

    /// 按位合并两组 `contain` 标志。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 是否为 `contain: none`。
    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0 == 0
    }

    /// 是否包含双轴 `size` 隔离。
    #[must_use]
    pub const fn size(self) -> bool {
        (self.0 & Self::SIZE.0) != 0
    }

    /// 是否包含单轴 `inline-size` 隔离。
    #[must_use]
    pub const fn inline_size(self) -> bool {
        (self.0 & Self::INLINE_SIZE.0) != 0
    }

    /// 是否包含 `layout` 隔离。
    #[must_use]
    pub const fn layout(self) -> bool {
        (self.0 & Self::LAYOUT.0) != 0
    }

    /// 是否包含 `style` 隔离。
    #[must_use]
    pub const fn style(self) -> bool {
        (self.0 & Self::STYLE.0) != 0
    }

    /// 是否包含 `paint` 隔离。
    #[must_use]
    pub const fn paint(self) -> bool {
        (self.0 & Self::PAINT.0) != 0
    }

    /// 是否为 `position: absolute` 与 `position: fixed` 后代建立包含块（`layout` 或 `paint`）。
    #[must_use]
    pub const fn establishes_containing_block(self) -> bool {
        self.layout() || self.paint()
    }

    /// 是否创建新的 CSS 层叠上下文（`layout` 或 `paint`；按 Filter Effects 2 不构成 Backdrop Root）。
    #[must_use]
    pub const fn creates_stacking_context(self) -> bool {
        self.layout() || self.paint()
    }

    /// 是否建立独立块格式化上下文（`layout` 或 `paint`）。
    #[must_use]
    pub const fn establishes_formatting_context(self) -> bool {
        self.layout() || self.paint()
    }

    /// 是否按 CSS Containment 2 抑制元素对外暴露基线（仅 `layout` 及其组合 `content`/`strict` 抑制；
    /// `size` / `inline-size` / `paint` 按规范保留基线对齐）。
    #[must_use]
    pub const fn suppresses_baseline(self) -> bool {
        self.layout()
    }

    /// 按 CSS Containment 2 规范序序列化计算值（折叠 `strict` / `content`，其余按
    /// `size|inline-size layout style paint` 空格拼接）。
    #[must_use]
    pub fn as_css_string(self) -> String {
        if self.is_none() {
            return "none".to_owned();
        }
        if self == Self::STRICT {
            return "strict".to_owned();
        }
        if self == Self::CONTENT {
            return "content".to_owned();
        }
        let mut parts = Vec::with_capacity(4);
        if self.size() {
            parts.push("size");
        } else if self.inline_size() {
            parts.push("inline-size");
        }
        if self.layout() {
            parts.push("layout");
        }
        if self.style() {
            parts.push("style");
        }
        if self.paint() {
            parts.push("paint");
        }
        parts.join(" ")
    }
}

/// CSS `will-change` 的派生布局/绘制语义与增量合成提示位标志（1 字节，`Copy + Eq + Hash`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WillChangeFlags(u8);

impl WillChangeFlags {
    /// `will-change: auto` 或仅含无副作用特性（如 `scroll-position`、`contents`、`color`）。
    pub const EMPTY: Self = Self(0);
    /// 列表中存在任意会创建层叠上下文的 CSS 属性。
    pub const CREATES_STACKING_CONTEXT: Self = Self(1 << 0);
    /// 列表中存在任意会为 `position: fixed`/`absolute` 建立包含块的 CSS 属性。
    pub const ESTABLISHES_FIXED_CB: Self = Self(1 << 1);
    /// 列表中存在任意按 W3C Filter Effects 2 创建 Backdrop Root 的 CSS 属性。
    pub const IS_BACKDROP_ROOT: Self = Self(1 << 2);
    /// 显式声明了 `opacity` 特征的自省标记（Tier 1B 跨 `1.0` 增量预分配统一由 [`Self::IS_BACKDROP_ROOT`] 驱动）。
    pub const HINTS_OPACITY: Self = Self(1 << 3);
    /// 显式声明了 2D 变换（`transform` / `translate` / `scale` / `rotate`）特征的自省标记。
    pub const HINTS_TRANSFORM: Self = Self(1 << 4);
    /// 列表中存在任意会为 `position: absolute` 建立包含块的 CSS 属性（如 `position`）。
    pub const ESTABLISHES_ABS_CB: Self = Self(1 << 5);

    /// 按位合并两组 `will-change` 语义标志。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 是否不含任何布局、合成或增量提示标志。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 是否按 CSS Will Change 1 创建层叠上下文。
    #[must_use]
    pub const fn creates_stacking_context(self) -> bool {
        (self.0 & Self::CREATES_STACKING_CONTEXT.0) != 0
    }

    /// 是否按 CSS Will Change 1 为 `position: fixed` / `absolute` 后代建立包含块。
    #[must_use]
    pub const fn establishes_fixed_cb(self) -> bool {
        (self.0 & Self::ESTABLISHES_FIXED_CB.0) != 0
    }

    /// 是否按 CSS Will Change 1 为 `position: absolute` 后代建立包含块（含所有固定定位包含块及 `will-change: position`）。
    #[must_use]
    pub const fn establishes_abs_cb(self) -> bool {
        self.establishes_fixed_cb() || (self.0 & Self::ESTABLISHES_ABS_CB.0) != 0
    }

    /// 是否按 W3C Filter Effects 2 创建 Backdrop Root。
    #[must_use]
    pub const fn is_backdrop_root(self) -> bool {
        (self.0 & Self::IS_BACKDROP_ROOT.0) != 0
    }

    /// 是否声明了 `opacity` 合成提示。
    #[must_use]
    pub const fn hints_opacity(self) -> bool {
        (self.0 & Self::HINTS_OPACITY.0) != 0
    }

    /// 是否声明了 2D 变换（`transform`/`translate`/`scale`/`rotate`）合成提示。
    #[must_use]
    pub const fn hints_transform(self) -> bool {
        (self.0 & Self::HINTS_TRANSFORM.0) != 0
    }

    /// 将单个标准 CSS 属性映射为对应的 `will-change` 规范副作用与合成提示。
    #[must_use]
    pub const fn from_standard_property(prop: StandardProperty) -> Self {
        use StandardProperty as P;
        match prop {
            P::Opacity => Self(
                Self::CREATES_STACKING_CONTEXT.0 | Self::IS_BACKDROP_ROOT.0 | Self::HINTS_OPACITY.0,
            ),
            P::Filter | P::BackdropFilter => Self(
                Self::CREATES_STACKING_CONTEXT.0
                    | Self::ESTABLISHES_FIXED_CB.0
                    | Self::IS_BACKDROP_ROOT.0,
            ),
            P::Mask | P::MaskImage | P::ClipPath | P::MixBlendMode => {
                Self(Self::CREATES_STACKING_CONTEXT.0 | Self::IS_BACKDROP_ROOT.0)
            }
            P::Transform | P::Translate | P::Scale | P::Rotate => Self(
                Self::CREATES_STACKING_CONTEXT.0
                    | Self::ESTABLISHES_FIXED_CB.0
                    | Self::HINTS_TRANSFORM.0,
            ),
            P::Contain | P::Perspective => {
                Self(Self::CREATES_STACKING_CONTEXT.0 | Self::ESTABLISHES_FIXED_CB.0)
            }
            P::Position => Self(Self::CREATES_STACKING_CONTEXT.0 | Self::ESTABLISHES_ABS_CB.0),
            P::Isolation | P::ZIndex | P::ContainerType | P::Container => {
                Self(Self::CREATES_STACKING_CONTEXT.0)
            }
            _ => Self::EMPTY,
        }
    }

    /// 按小写 CSS 属性名查询对应的 `will-change` 语义标志。
    #[must_use]
    pub fn from_property_name(lower: &str) -> Self {
        StandardProperty::from_css_name(lower).map_or(Self::EMPTY, Self::from_standard_property)
    }
}

/// 将已解析的 `contain` 值解析为 [`ContainFlags`]；语法非法或含互斥/重复项时返回 `None`。
pub(crate) fn parse_contain_flags(value: &CssValue) -> Option<ContainFlags> {
    let items = space_items(value)?;
    if items.is_empty() {
        return None;
    }
    if let [single] = items {
        let lower = as_ident_lower(single)?;
        match lower.as_str() {
            "none" => return Some(ContainFlags::NONE),
            "strict" => return Some(ContainFlags::STRICT),
            "content" => return Some(ContainFlags::CONTENT),
            _ => {}
        }
    }
    let mut flags = ContainFlags::NONE;
    let mut seen_size = false;
    let mut seen_layout = false;
    let mut seen_style = false;
    let mut seen_paint = false;
    for item in items {
        let lower = as_ident_lower(item)?;
        match lower.as_str() {
            "size" => {
                if seen_size {
                    return None;
                }
                seen_size = true;
                flags = flags.union(ContainFlags::SIZE);
            }
            "inline-size" => {
                if seen_size {
                    return None;
                }
                seen_size = true;
                flags = flags.union(ContainFlags::INLINE_SIZE);
            }
            "layout" => {
                if seen_layout {
                    return None;
                }
                seen_layout = true;
                flags = flags.union(ContainFlags::LAYOUT);
            }
            "style" => {
                if seen_style {
                    return None;
                }
                seen_style = true;
                flags = flags.union(ContainFlags::STYLE);
            }
            "paint" => {
                if seen_paint {
                    return None;
                }
                seen_paint = true;
                flags = flags.union(ContainFlags::PAINT);
            }
            _ => return None,
        }
    }
    Some(flags)
}

/// 从已解析的 `will-change` 值提取合并后的 [`WillChangeFlags`]。
pub(crate) fn parse_will_change_flags(value: &CssValue) -> WillChangeFlags {
    if as_ident_lower(value).as_deref() == Some("auto") {
        return WillChangeFlags::EMPTY;
    }
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let mut flags = WillChangeFlags::EMPTY;
    for item in items {
        if let Some(ident) = extract_ident_text(item) {
            let lower = ident.to_ascii_lowercase();
            flags = flags.union(WillChangeFlags::from_property_name(&lower));
        }
    }
    flags
}

fn unsupported_impl(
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

macro_rules! unsupported {
    ($prop:expr, $raw:expr, $reason:expr, $suggestion:expr $(,)?) => {
        unsupported_impl(
            $prop,
            $raw,
            crate::cascade::capability::cap_reason!($reason),
            crate::cascade::capability::cap_hint!($suggestion),
        )
    };
}

/// 在 `CapabilityMatrix::CURRENT` 下校验 `contain` 取值（兼容 Tailwind 4 的多槽位 `var()` 组合）。
pub(crate) fn check_contain_value(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "contain",
            raw_value,
            "invalid `contain` value",
            "use `none`, `strict`, `content`, or a space-separated subset of `size | inline-size`, `layout`, `style`, `paint`",
        ));
    };
    if items.is_empty() {
        return Err(unsupported!(
            "contain",
            raw_value,
            "empty `contain` value",
            "use `none`, `strict`, `content`, or containment keywords such as `layout paint`",
        ));
    }
    let has_var = items.iter().any(|it| matches!(it, CssValue::Var { .. }));
    if !has_var {
        return if parse_contain_flags(value).is_some() {
            Ok(())
        } else {
            Err(unsupported!(
                "contain",
                raw_value,
                "invalid or conflicting `contain` keyword combination",
                "use `none`, `strict`, `content`, or unique keywords from `size | inline-size`, `layout`, `style`, `paint`",
            ))
        };
    }
    if items.len() > MAX_CONTAIN_VAR_ITEMS {
        return Err(unsupported!(
            "contain",
            raw_value,
            "`contain` value exceeds maximum token count",
            "combine at most four containment flags (`size`/`inline-size`, `layout`, `style`, `paint`)",
        ));
    }
    let mut seen_standalone = false;
    let mut seen_size = false;
    let mut seen_layout = false;
    let mut seen_style = false;
    let mut seen_paint = false;
    let mut static_count = 0usize;
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        static_count += 1;
        let Some(lower) = as_ident_lower(item) else {
            return Err(unsupported!(
                "contain",
                raw_value,
                "invalid non-keyword token in `contain`",
                "use `none`, `strict`, `content`, or keywords from `size | inline-size`, `layout`, `style`, `paint`",
            ));
        };
        match lower.as_str() {
            "none" | "strict" | "content" => {
                if seen_standalone || static_count > 1 {
                    return Err(unsupported!(
                        "contain",
                        raw_value,
                        "`none`, `strict`, and `content` cannot be combined with other `contain` keywords",
                        "use `none`, `strict`, or `content` alone, or list individual flags (`size`, `layout`, `style`, `paint`)",
                    ));
                }
                seen_standalone = true;
            }
            "size" | "inline-size" => {
                if seen_standalone || seen_size {
                    return Err(unsupported!(
                        "contain",
                        raw_value,
                        "conflicting or duplicate size keyword in `contain`",
                        "specify at most one of `size` or `inline-size`",
                    ));
                }
                seen_size = true;
            }
            "layout" => {
                if seen_standalone || seen_layout {
                    return Err(unsupported!(
                        "contain",
                        raw_value,
                        "conflicting or duplicate `layout` keyword in `contain`",
                        "specify `layout` at most once and not alongside `none`/`strict`/`content`",
                    ));
                }
                seen_layout = true;
            }
            "style" => {
                if seen_standalone || seen_style {
                    return Err(unsupported!(
                        "contain",
                        raw_value,
                        "conflicting or duplicate `style` keyword in `contain`",
                        "specify `style` at most once and not alongside `none`/`strict`/`content`",
                    ));
                }
                seen_style = true;
            }
            "paint" => {
                if seen_standalone || seen_paint {
                    return Err(unsupported!(
                        "contain",
                        raw_value,
                        "conflicting or duplicate `paint` keyword in `contain`",
                        "specify `paint` at most once and not alongside `none`/`strict`/`content`",
                    ));
                }
                seen_paint = true;
            }
            _ => {
                return Err(unsupported!(
                    "contain",
                    raw_value,
                    "unsupported `contain` keyword",
                    "use `none`, `strict`, `content`, or a subset of `size | inline-size`, `layout`, `style`, `paint`",
                ));
            }
        }
    }
    Ok(())
}

/// 在 `CapabilityMatrix::CURRENT` 下校验 `will-change` 取值（拒绝非法排除词与未支持属性名，零静默吞掉）。
pub(crate) fn check_will_change_value(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("auto") {
        return Ok(());
    }
    let items = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if items.is_empty() || items.len() > MAX_WILL_CHANGE_ITEMS {
        return Err(unsupported!(
            "will-change",
            raw_value,
            "`will-change` must list between 1 and 64 animateable features",
            "use `auto`, `scroll-position`, `contents`, or a comma-separated list of supported CSS property names",
        ));
    }
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        let Some(ident) = extract_ident_text(item) else {
            return Err(unsupported!(
                "will-change",
                raw_value,
                "invalid `will-change` feature token",
                "use `auto`, `scroll-position`, `contents`, or comma-separated supported CSS property names",
            ));
        };
        let lower = ident.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "will-change"
                | "none"
                | "all"
                | "auto"
                | "default"
                | "initial"
                | "inherit"
                | "unset"
                | "revert"
                | "revert-layer"
        ) {
            return Err(unsupported!(
                "will-change",
                raw_value,
                "excluded keyword is not allowed as an animateable feature in `will-change`",
                "use `will-change: auto` alone, or list `scroll-position`, `contents`, or supported CSS property names",
            ));
        }
        if matches!(lower.as_str(), "scroll-position" | "contents") {
            continue;
        }
        let Some(std_prop) = StandardProperty::from_css_name(&lower) else {
            return Err(unsupported!(
                "will-change",
                raw_value,
                "unknown CSS property name in `will-change`",
                "list `scroll-position`, `contents`, or a supported ZenUI CSS property name such as `transform` or `opacity`",
            ));
        };
        let status = standard_property_status(std_prop);
        if !status.is_supported() {
            return Err(CapabilityError::new(
                format!("will-change: {raw_value}"),
                status,
            ));
        }
    }
    Ok(())
}

/// 在 `CapabilityMatrix::CURRENT` 下校验 `all` 简写的非全局关键字值（顶层 `CssValue::Wide` 与
/// `CssValue::Var` 已在上层门禁放行，进入此函数即说明为非法非全局关键字取值）。
pub(crate) fn check_all_value(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let _ = value;
    Err(unsupported!(
        "all",
        raw_value,
        "`all` only accepts CSS-wide keywords (`initial`, `inherit`, `unset`, `revert`, `revert-layer`)",
        "use `initial`, `inherit`, `unset`, `revert`, or `revert-layer` (and re-declare `display`/`cursor` when resetting them)",
    ))
}
