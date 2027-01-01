//! CSS 简写展开与方向相关逻辑属性到物理长手的统一映射。
//!
//! 简写展开与逻辑映射在 `direction` 求值后于同一阶段执行：
//! - 逻辑简写（如 `padding-inline: 10px 20px`、`border-inline: 1px solid red`）先按方向
//!   解析出对应物理长手，再展开声明分量；
//! - 含 `var()` 的简写进入待代换状态（[`ExpandedDecl::PendingShorthand`]），所有目标物理长手
//!   携带原始 [`CascadeKey`] 参与级联决胜，胜出后再在计算值阶段代换 `var()` 并展开；
//! - `all` 简写按 CSS Cascade 5 严格排除 `direction` 与全部自定义属性。

use std::borrow::Cow;

use zenui_css_ir::value::{CssValue, ListSeparator, Unit};

use super::capability::{CapabilityMatrix, CapabilityProfile};
use super::capability_props::standard_property_status;
#[cfg(feature = "runtime-css")]
use super::decl_validate::is_valid_shorthand_component;
#[cfg(feature = "runtime-css")]
use super::decl_validate_fn::{
    repeat_counts_have_strict_ints, steps_args_have_strict_ints,
    top_level_non_zero_numbers_are_ints,
};
use super::property::{CustomPropId, StandardProperty};
#[cfg(feature = "runtime-css")]
use super::resolve_custom::reparse_substituted_value;
use super::shorthand_bg_font::{
    expand_background_position, expand_background_shorthand, expand_font_shorthand,
};
#[cfg(not(feature = "runtime-css"))]
pub(crate) use super::shorthand_expand::expand_shorthand_after_var_ast;
pub(crate) use super::shorthand_expand::serialize_css_value_raw;
use super::shorthand_expand::{
    expand_animation_shorthand, expand_border_shorthand, expand_columns, expand_container,
    expand_flex_shorthand, expand_grid_line_shorthand, expand_list_style, expand_outline_shorthand,
    expand_place_shorthand, expand_text_decoration, expand_text_wrap, expand_transition_shorthand,
    expand_white_space,
};
use super::shorthand_grid_flex::{
    expand_animation_range, expand_flex_flow, expand_grid_area, expand_grid_shorthand,
    expand_grid_template, expand_mask_shorthand,
};
use super::types::CascadeDirection;
use super::value::css_value_contains_var;

/// 展开后参与物理长手级联的单项声明。
#[derive(Clone, Debug)]
pub(crate) enum ExpandedDecl {
    /// 已确定的物理长手与值（驻留池值直接以 `Cow::Borrowed` 借用，零堆拷贝）。
    Direct {
        target: StandardProperty,
        value: Cow<'static, CssValue>,
        raw_var_text: Option<Cow<'static, str>>,
        direct_var_id: Option<CustomPropId>,
        has_var_or_attr: bool,
    },
    /// 含 `var()` 的简写：待 `var()` 代换后按原简写语法展开并提取 `target` 分量。
    PendingShorthand {
        target: StandardProperty,
        shorthand: StandardProperty,
        raw_text: String,
        #[cfg(any(not(feature = "runtime-css"), test))]
        value: Cow<'static, CssValue>,
    },
}

/// 返回属性在给定方向下的逻辑-物理映射目标（非逻辑属性返回自身）。
pub(crate) fn logical_to_physical(
    prop: StandardProperty,
    dir: CascadeDirection,
) -> StandardProperty {
    map_logical_longhand(prop, dir)
}

/// 返回属性在给定方向下的逻辑-物理映射目标（非逻辑属性返回自身）。
pub(crate) fn map_logical_longhand(
    prop: StandardProperty,
    dir: CascadeDirection,
) -> StandardProperty {
    use StandardProperty as P;
    let is_rtl = dir == CascadeDirection::Rtl;
    match prop {
        P::PaddingInlineStart => {
            if is_rtl {
                P::PaddingRight
            } else {
                P::PaddingLeft
            }
        }
        P::PaddingInlineEnd => {
            if is_rtl {
                P::PaddingLeft
            } else {
                P::PaddingRight
            }
        }
        P::PaddingBlockStart => P::PaddingTop,
        P::PaddingBlockEnd => P::PaddingBottom,

        P::MarginInlineStart => {
            if is_rtl {
                P::MarginRight
            } else {
                P::MarginLeft
            }
        }
        P::MarginInlineEnd => {
            if is_rtl {
                P::MarginLeft
            } else {
                P::MarginRight
            }
        }
        P::MarginBlockStart => P::MarginTop,
        P::MarginBlockEnd => P::MarginBottom,

        P::InsetInlineStart => {
            if is_rtl {
                P::Right
            } else {
                P::Left
            }
        }
        P::InsetInlineEnd => {
            if is_rtl {
                P::Left
            } else {
                P::Right
            }
        }
        P::InsetBlockStart => P::Top,
        P::InsetBlockEnd => P::Bottom,

        P::BorderInlineStartWidth => {
            if is_rtl {
                P::BorderRightWidth
            } else {
                P::BorderLeftWidth
            }
        }
        P::BorderInlineEndWidth => {
            if is_rtl {
                P::BorderLeftWidth
            } else {
                P::BorderRightWidth
            }
        }
        P::BorderBlockStartWidth => P::BorderTopWidth,
        P::BorderBlockEndWidth => P::BorderBottomWidth,

        P::BorderInlineStartStyle => {
            if is_rtl {
                P::BorderRightStyle
            } else {
                P::BorderLeftStyle
            }
        }
        P::BorderInlineEndStyle => {
            if is_rtl {
                P::BorderLeftStyle
            } else {
                P::BorderRightStyle
            }
        }
        P::BorderBlockStartStyle => P::BorderTopStyle,
        P::BorderBlockEndStyle => P::BorderBottomStyle,

        P::BorderInlineStartColor => {
            if is_rtl {
                P::BorderRightColor
            } else {
                P::BorderLeftColor
            }
        }
        P::BorderInlineEndColor => {
            if is_rtl {
                P::BorderLeftColor
            } else {
                P::BorderRightColor
            }
        }
        P::BorderBlockStartColor => P::BorderTopColor,
        P::BorderBlockEndColor => P::BorderBottomColor,

        P::BorderStartStartRadius => {
            if is_rtl {
                P::BorderTopRightRadius
            } else {
                P::BorderTopLeftRadius
            }
        }
        P::BorderStartEndRadius => {
            if is_rtl {
                P::BorderTopLeftRadius
            } else {
                P::BorderTopRightRadius
            }
        }
        P::BorderEndStartRadius => {
            if is_rtl {
                P::BorderBottomRightRadius
            } else {
                P::BorderBottomLeftRadius
            }
        }
        P::BorderEndEndRadius => {
            if is_rtl {
                P::BorderBottomLeftRadius
            } else {
                P::BorderBottomRightRadius
            }
        }
        P::CornerStartStartShape => {
            if is_rtl {
                P::CornerTopRightShape
            } else {
                P::CornerTopLeftShape
            }
        }
        P::CornerStartEndShape => {
            if is_rtl {
                P::CornerTopLeftShape
            } else {
                P::CornerTopRightShape
            }
        }
        P::CornerEndStartShape => {
            if is_rtl {
                P::CornerBottomRightShape
            } else {
                P::CornerBottomLeftShape
            }
        }
        P::CornerEndEndShape => {
            if is_rtl {
                P::CornerBottomLeftShape
            } else {
                P::CornerBottomRightShape
            }
        }

        P::ScrollMarginInlineStart => {
            if is_rtl {
                P::ScrollMarginRight
            } else {
                P::ScrollMarginLeft
            }
        }
        P::ScrollMarginInlineEnd => {
            if is_rtl {
                P::ScrollMarginLeft
            } else {
                P::ScrollMarginRight
            }
        }
        P::ScrollMarginBlockStart => P::ScrollMarginTop,
        P::ScrollMarginBlockEnd => P::ScrollMarginBottom,

        P::ScrollPaddingInlineStart => {
            if is_rtl {
                P::ScrollPaddingRight
            } else {
                P::ScrollPaddingLeft
            }
        }
        P::ScrollPaddingInlineEnd => {
            if is_rtl {
                P::ScrollPaddingLeft
            } else {
                P::ScrollPaddingRight
            }
        }
        P::ScrollPaddingBlockStart => P::ScrollPaddingTop,
        P::ScrollPaddingBlockEnd => P::ScrollPaddingBottom,

        P::InlineSize => P::Width,
        P::BlockSize => P::Height,
        P::MinInlineSize => P::MinWidth,
        P::MaxInlineSize => P::MaxWidth,
        P::MinBlockSize => P::MinHeight,
        P::MaxBlockSize => P::MaxHeight,

        P::OverflowInline => P::OverflowX,
        P::OverflowBlock => P::OverflowY,
        P::OverscrollBehaviorInline => P::OverscrollBehaviorX,
        P::OverscrollBehaviorBlock => P::OverscrollBehaviorY,

        other => other,
    }
}

/// 将逻辑长手及 CSS 遗留前缀别名映射到统一参与级联决胜的规范物理属性。
pub(crate) fn canonical_physical_prop(
    prop: StandardProperty,
    dir: CascadeDirection,
) -> StandardProperty {
    match map_logical_longhand(prop, dir) {
        StandardProperty::WebkitUserSelect => StandardProperty::UserSelect,
        StandardProperty::WebkitBoxDecorationBreak => StandardProperty::BoxDecorationBreak,
        other => other,
    }
}

/// 判定两个标准 CSS 属性在任意书写方向（LTR/RTL）下展开为规范物理长手后是否存在交集。
///
/// 由 `shorthand_targets` 与 `canonical_physical_prop` 单源驱动，保证对称且覆盖 `all`、
/// 全部简写/逻辑属性与别名，避免调用方平行维护影子属性分组表。
pub(crate) fn standard_properties_may_overlap(a: StandardProperty, b: StandardProperty) -> bool {
    if a == b {
        return true;
    }
    if a == StandardProperty::All {
        return b != StandardProperty::Direction;
    }
    if b == StandardProperty::All {
        return a != StandardProperty::Direction;
    }
    if !a.is_shorthand() && !b.is_shorthand() && !a.is_logical() && !b.is_logical() {
        return canonical_physical_prop(a, CascadeDirection::Ltr)
            == canonical_physical_prop(b, CascadeDirection::Ltr);
    }
    let physical_targets = |prop: StandardProperty| -> Vec<StandardProperty> {
        if prop.is_shorthand() {
            let mut list = shorthand_targets(prop, CascadeDirection::Ltr);
            for target in shorthand_targets(prop, CascadeDirection::Rtl) {
                if !list.contains(&target) {
                    list.push(target);
                }
            }
            list
        } else {
            let ltr = canonical_physical_prop(prop, CascadeDirection::Ltr);
            let rtl = canonical_physical_prop(prop, CascadeDirection::Rtl);
            if ltr == rtl {
                vec![ltr]
            } else {
                vec![ltr, rtl]
            }
        }
    };
    let targets_a = physical_targets(a);
    let targets_b = physical_targets(b);
    targets_a.iter().any(|target| targets_b.contains(target))
}

/// 将驻留或拥有简写按 `dir` 与能力矩阵零分配展开写入 `out`：
/// 常见 4 边 / 2 边简写直接以 `Cow::Borrowed(&'static CssValue)` 复用驻留池节点，免去 `Vec` 与 AST 克隆。
pub(crate) fn expand_to_physical_into(
    prop: StandardProperty,
    value: Cow<'static, CssValue>,
    raw_var_text: Option<&str>,
    dir: CascadeDirection,
    capability: CapabilityMatrix,
    out: &mut Vec<ExpandedDecl>,
) {
    out.clear();
    if !prop.is_shorthand() {
        let has_var_or_attr =
            css_value_contains_var(&value) || super::value::css_value_contains_attr(&value);
        out.push(ExpandedDecl::Direct {
            target: canonical_physical_prop(prop, dir),
            value,
            raw_var_text: raw_var_text.map(|s| Cow::Owned(s.to_owned())),
            direct_var_id: None,
            has_var_or_attr,
        });
        return;
    }
    if let CssValue::Wide(kw) = *value {
        for target in shorthand_targets_for(prop, dir, capability) {
            out.push(ExpandedDecl::Direct {
                target,
                value: Cow::Owned(CssValue::Wide(kw)),
                raw_var_text: None,
                direct_var_id: None,
                has_var_or_attr: false,
            });
        }
        return;
    }
    if css_value_contains_var(&value) || super::value::css_value_contains_attr(&value) {
        let raw = raw_var_text
            .map(str::to_owned)
            .unwrap_or_else(|| serialize_css_value_raw(&value));
        for target in shorthand_targets_for(prop, dir, capability) {
            out.push(ExpandedDecl::PendingShorthand {
                target,
                shorthand: prop,
                raw_text: raw.clone(),
                #[cfg(any(not(feature = "runtime-css"), test))]
                value: value.clone(),
            });
        }
        return;
    }
    if let Cow::Borrowed(static_val) = value
        && try_expand_borrowed_sides_into(prop, static_val, dir, out)
    {
        return;
    }
    if let Some(expanded) = expand_concrete_shorthand(prop, &value, dir) {
        out.extend(
            expanded
                .into_iter()
                .map(|(target, v)| ExpandedDecl::Direct {
                    target,
                    value: Cow::Owned(v),
                    raw_var_text: None,
                    direct_var_id: None,
                    has_var_or_attr: false,
                }),
        );
    }
}

/// 零堆分配快路径：将 4 边 / 2 边（及无 `/` 的 `border-radius`）静态驻留简写直接借用展开至 `out`。
fn try_expand_borrowed_sides_into(
    prop: StandardProperty,
    static_val: &'static CssValue,
    dir: CascadeDirection,
    out: &mut Vec<ExpandedDecl>,
) -> bool {
    use StandardProperty as P;
    let items: &'static [CssValue] = match static_val {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => {
            if items.iter().any(|v| matches!(v, CssValue::Ratio { .. })) {
                return false;
            }
            items.as_slice()
        }
        CssValue::Ratio { .. } => return false,
        other => std::slice::from_ref(other),
    };
    let push_direct =
        |out: &mut Vec<ExpandedDecl>, target: StandardProperty, v: &'static CssValue| {
            out.push(ExpandedDecl::Direct {
                target,
                value: Cow::Borrowed(v),
                raw_var_text: None,
                direct_var_id: None,
                has_var_or_attr: false,
            });
        };
    let expand4 = |out: &mut Vec<ExpandedDecl>, sides: [StandardProperty; 4]| {
        let [t, r, b, l] = sides;
        match items {
            [a] => {
                push_direct(out, t, a);
                push_direct(out, r, a);
                push_direct(out, b, a);
                push_direct(out, l, a);
            }
            [v, h] => {
                push_direct(out, t, v);
                push_direct(out, r, h);
                push_direct(out, b, v);
                push_direct(out, l, h);
            }
            [top, h, bot] => {
                push_direct(out, t, top);
                push_direct(out, r, h);
                push_direct(out, b, bot);
                push_direct(out, l, h);
            }
            [top, right, bot, left] => {
                push_direct(out, t, top);
                push_direct(out, r, right);
                push_direct(out, b, bot);
                push_direct(out, l, left);
            }
            _ => {}
        }
    };
    let expand2 = |out: &mut Vec<ExpandedDecl>,
                   first: StandardProperty,
                   second: StandardProperty| {
        match items {
            [a] => {
                push_direct(out, first, a);
                push_direct(out, second, a);
            }
            [a, b] => {
                push_direct(out, first, a);
                push_direct(out, second, b);
            }
            _ => {}
        }
    };
    let is_rtl = dir == CascadeDirection::Rtl;
    match prop {
        P::Padding => expand4(
            out,
            [
                P::PaddingTop,
                P::PaddingRight,
                P::PaddingBottom,
                P::PaddingLeft,
            ],
        ),
        P::PaddingInline => {
            let (s, e) = if is_rtl {
                (P::PaddingRight, P::PaddingLeft)
            } else {
                (P::PaddingLeft, P::PaddingRight)
            };
            expand2(out, s, e);
        }
        P::PaddingBlock => expand2(out, P::PaddingTop, P::PaddingBottom),
        P::Margin => expand4(
            out,
            [P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft],
        ),
        P::MarginInline => {
            let (s, e) = if is_rtl {
                (P::MarginRight, P::MarginLeft)
            } else {
                (P::MarginLeft, P::MarginRight)
            };
            expand2(out, s, e);
        }
        P::MarginBlock => expand2(out, P::MarginTop, P::MarginBottom),
        P::Inset => expand4(out, [P::Top, P::Right, P::Bottom, P::Left]),
        P::InsetInline => {
            let (s, e) = if is_rtl {
                (P::Right, P::Left)
            } else {
                (P::Left, P::Right)
            };
            expand2(out, s, e);
        }
        P::InsetBlock => expand2(out, P::Top, P::Bottom),
        P::ScrollMargin => expand4(
            out,
            [
                P::ScrollMarginTop,
                P::ScrollMarginRight,
                P::ScrollMarginBottom,
                P::ScrollMarginLeft,
            ],
        ),
        P::ScrollMarginInline => {
            let (s, e) = if is_rtl {
                (P::ScrollMarginRight, P::ScrollMarginLeft)
            } else {
                (P::ScrollMarginLeft, P::ScrollMarginRight)
            };
            expand2(out, s, e);
        }
        P::ScrollMarginBlock => expand2(out, P::ScrollMarginTop, P::ScrollMarginBottom),
        P::ScrollPadding => expand4(
            out,
            [
                P::ScrollPaddingTop,
                P::ScrollPaddingRight,
                P::ScrollPaddingBottom,
                P::ScrollPaddingLeft,
            ],
        ),
        P::ScrollPaddingInline => {
            let (s, e) = if is_rtl {
                (P::ScrollPaddingRight, P::ScrollPaddingLeft)
            } else {
                (P::ScrollPaddingLeft, P::ScrollPaddingRight)
            };
            expand2(out, s, e);
        }
        P::ScrollPaddingBlock => expand2(out, P::ScrollPaddingTop, P::ScrollPaddingBottom),
        P::BorderWidth => expand4(
            out,
            [
                P::BorderTopWidth,
                P::BorderRightWidth,
                P::BorderBottomWidth,
                P::BorderLeftWidth,
            ],
        ),
        P::BorderInlineWidth => {
            let (s, e) = if is_rtl {
                (P::BorderRightWidth, P::BorderLeftWidth)
            } else {
                (P::BorderLeftWidth, P::BorderRightWidth)
            };
            expand2(out, s, e);
        }
        P::BorderBlockWidth => expand2(out, P::BorderTopWidth, P::BorderBottomWidth),
        P::BorderStyle => expand4(
            out,
            [
                P::BorderTopStyle,
                P::BorderRightStyle,
                P::BorderBottomStyle,
                P::BorderLeftStyle,
            ],
        ),
        P::BorderInlineStyle => {
            let (s, e) = if is_rtl {
                (P::BorderRightStyle, P::BorderLeftStyle)
            } else {
                (P::BorderLeftStyle, P::BorderRightStyle)
            };
            expand2(out, s, e);
        }
        P::BorderBlockStyle => expand2(out, P::BorderTopStyle, P::BorderBottomStyle),
        P::BorderColor => expand4(
            out,
            [
                P::BorderTopColor,
                P::BorderRightColor,
                P::BorderBottomColor,
                P::BorderLeftColor,
            ],
        ),
        P::BorderInlineColor => {
            let (s, e) = if is_rtl {
                (P::BorderRightColor, P::BorderLeftColor)
            } else {
                (P::BorderLeftColor, P::BorderRightColor)
            };
            expand2(out, s, e);
        }
        P::BorderBlockColor => expand2(out, P::BorderTopColor, P::BorderBottomColor),
        P::BorderRadius => {
            if items.iter().any(|v| matches!(v, CssValue::Delim('/'))) {
                return false;
            }
            if !items.is_empty() && items.len() <= 4 && items.iter().all(is_valid_radius_item) {
                expand4(
                    out,
                    [
                        P::BorderTopLeftRadius,
                        P::BorderTopRightRadius,
                        P::BorderBottomRightRadius,
                        P::BorderBottomLeftRadius,
                    ],
                );
            }
        }
        P::CornerShape => {
            if !items.is_empty()
                && items.len() <= 4
                && items
                    .iter()
                    .all(|v| super::corner_shape::is_valid_corner_shape_item(v, true))
            {
                expand4(
                    out,
                    [
                        P::CornerTopLeftShape,
                        P::CornerTopRightShape,
                        P::CornerBottomRightShape,
                        P::CornerBottomLeftShape,
                    ],
                );
            }
        }
        P::Gap => expand2(out, P::RowGap, P::ColumnGap),
        P::Overflow => expand2(out, P::OverflowX, P::OverflowY),
        P::OverscrollBehavior => expand2(out, P::OverscrollBehaviorX, P::OverscrollBehaviorY),
        _ => return false,
    }
    true
}

/// 将任意标准声明按 `dir` 与能力矩阵展开并映射为物理长手列表（供级联决胜使用）。
#[allow(dead_code)]
pub(crate) fn expand_to_physical(
    prop: StandardProperty,
    value: &CssValue,
    raw_var_text: Option<&str>,
    dir: CascadeDirection,
    capability: CapabilityMatrix,
) -> Vec<ExpandedDecl> {
    if !prop.is_shorthand() {
        let has_var_or_attr =
            css_value_contains_var(value) || super::value::css_value_contains_attr(value);
        return vec![ExpandedDecl::Direct {
            target: canonical_physical_prop(prop, dir),
            value: Cow::Owned(value.clone()),
            raw_var_text: raw_var_text.map(|s| Cow::Owned(s.to_owned())),
            direct_var_id: None,
            has_var_or_attr,
        }];
    }
    if let CssValue::Wide(kw) = value {
        return shorthand_targets_for(prop, dir, capability)
            .into_iter()
            .map(|target| ExpandedDecl::Direct {
                target,
                value: Cow::Owned(CssValue::Wide(*kw)),
                raw_var_text: None,
                direct_var_id: None,
                has_var_or_attr: false,
            })
            .collect();
    }
    if css_value_contains_var(value) || super::value::css_value_contains_attr(value) {
        let raw = raw_var_text
            .map(str::to_owned)
            .unwrap_or_else(|| serialize_css_value_raw(value));
        return shorthand_targets_for(prop, dir, capability)
            .into_iter()
            .map(|target| ExpandedDecl::PendingShorthand {
                target,
                shorthand: prop,
                raw_text: raw.clone(),
                #[cfg(any(not(feature = "runtime-css"), test))]
                value: Cow::Owned(value.clone()),
            })
            .collect();
    }
    expand_concrete_shorthand(prop, value, dir)
        .unwrap_or_default()
        .into_iter()
        .map(|(target, v)| ExpandedDecl::Direct {
            target,
            value: Cow::Owned(v),
            raw_var_text: None,
            direct_var_id: None,
            has_var_or_attr: false,
        })
        .collect()
}

/// 在 `var()` 代换完成后重新解析并展开待代换简写，校验全部分量合法性与当前能力矩阵约束（整条简写原子 IACVT）；
/// 若代换后语法非法、超出能力矩阵、含嵌套 CSS 全局关键字或包含 `!important` 注入则返回 `None`。
#[cfg(feature = "runtime-css")]
pub(crate) fn expand_shorthand_after_var(
    shorthand: StandardProperty,
    substituted_text: &str,
    dir: CascadeDirection,
    capability: CapabilityMatrix,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    let val = reparse_substituted_value(shorthand.css_name(), substituted_text)?;
    if let CssValue::Wide(kw) = val {
        capability
            .check_substituted_property_value(shorthand, &val, substituted_text)
            .ok()?;
        return Some(
            shorthand_targets_for(shorthand, dir, capability)
                .into_iter()
                .map(|t| (t, CssValue::Wide(kw)))
                .collect(),
        );
    }
    if css_value_contains_var(&val) || super::value::css_value_contains_attr(&val) {
        return None;
    }
    capability
        .check_substituted_property_value(shorthand, &val, substituted_text)
        .ok()?;
    if shorthand == StandardProperty::Columns
        && !top_level_non_zero_numbers_are_ints(substituted_text, true)
    {
        return None;
    }
    if matches!(
        shorthand,
        StandardProperty::GridColumn | StandardProperty::GridRow | StandardProperty::GridArea
    ) && !top_level_non_zero_numbers_are_ints(substituted_text, false)
    {
        return None;
    }
    if matches!(
        shorthand,
        StandardProperty::GridTemplate | StandardProperty::Grid
    ) && !repeat_counts_have_strict_ints(substituted_text)
    {
        return None;
    }
    if matches!(
        shorthand,
        StandardProperty::Animation | StandardProperty::Transition
    ) && !steps_args_have_strict_ints(substituted_text)
    {
        return None;
    }
    let expanded = expand_concrete_shorthand(shorthand, &val, dir)?;
    if !expanded
        .iter()
        .all(|(lh, sub)| is_valid_shorthand_component(*lh, sub))
    {
        return None;
    }
    Some(expanded)
}

/// 返回某简写属性在给定方向下的全部物理长手列表（`FULL_CASCADE` 全集语义）。
pub(crate) fn shorthand_targets(
    prop: StandardProperty,
    dir: CascadeDirection,
) -> Vec<StandardProperty> {
    shorthand_targets_for(prop, dir, CapabilityMatrix::FULL_CASCADE)
}

/// 按能力矩阵档位返回某简写属性在给定方向下影响的全部物理长手列表。
///
/// 在 [`CapabilityProfile::Current`] 下，`all` 仅展开至当前受支持的标准物理长手
/// （严格排除 `direction`、遗留别名与自定义属性），保证零未支持槽位静默写入。
pub(crate) fn shorthand_targets_for(
    prop: StandardProperty,
    dir: CascadeDirection,
    capability: CapabilityMatrix,
) -> Vec<StandardProperty> {
    use StandardProperty as P;
    let is_rtl = dir == CascadeDirection::Rtl;
    match prop {
        P::All => StandardProperty::ALL
            .iter()
            .copied()
            .filter(|p| {
                !p.is_shorthand()
                    && !p.is_logical()
                    && !p.is_rejected_in_full_cascade()
                    && !matches!(
                        *p,
                        P::Direction | P::WebkitUserSelect | P::WebkitBoxDecorationBreak
                    )
                    && (capability.profile() == CapabilityProfile::FullCascade
                        || standard_property_status(*p).is_supported())
            })
            .collect(),
        P::Padding => vec![
            P::PaddingTop,
            P::PaddingRight,
            P::PaddingBottom,
            P::PaddingLeft,
        ],
        P::PaddingInline => {
            if is_rtl {
                vec![P::PaddingRight, P::PaddingLeft]
            } else {
                vec![P::PaddingLeft, P::PaddingRight]
            }
        }
        P::PaddingBlock => vec![P::PaddingTop, P::PaddingBottom],

        P::Margin => vec![P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft],
        P::MarginInline => {
            if is_rtl {
                vec![P::MarginRight, P::MarginLeft]
            } else {
                vec![P::MarginLeft, P::MarginRight]
            }
        }
        P::MarginBlock => vec![P::MarginTop, P::MarginBottom],

        P::Inset => vec![P::Top, P::Right, P::Bottom, P::Left],
        P::InsetInline => {
            if is_rtl {
                vec![P::Right, P::Left]
            } else {
                vec![P::Left, P::Right]
            }
        }
        P::InsetBlock => vec![P::Top, P::Bottom],

        P::ScrollMargin => vec![
            P::ScrollMarginTop,
            P::ScrollMarginRight,
            P::ScrollMarginBottom,
            P::ScrollMarginLeft,
        ],
        P::ScrollMarginInline => {
            if is_rtl {
                vec![P::ScrollMarginRight, P::ScrollMarginLeft]
            } else {
                vec![P::ScrollMarginLeft, P::ScrollMarginRight]
            }
        }
        P::ScrollMarginBlock => vec![P::ScrollMarginTop, P::ScrollMarginBottom],

        P::ScrollPadding => vec![
            P::ScrollPaddingTop,
            P::ScrollPaddingRight,
            P::ScrollPaddingBottom,
            P::ScrollPaddingLeft,
        ],
        P::ScrollPaddingInline => {
            if is_rtl {
                vec![P::ScrollPaddingRight, P::ScrollPaddingLeft]
            } else {
                vec![P::ScrollPaddingLeft, P::ScrollPaddingRight]
            }
        }
        P::ScrollPaddingBlock => vec![P::ScrollPaddingTop, P::ScrollPaddingBottom],

        P::BorderWidth => vec![
            P::BorderTopWidth,
            P::BorderRightWidth,
            P::BorderBottomWidth,
            P::BorderLeftWidth,
        ],
        P::BorderInlineWidth => {
            if is_rtl {
                vec![P::BorderRightWidth, P::BorderLeftWidth]
            } else {
                vec![P::BorderLeftWidth, P::BorderRightWidth]
            }
        }
        P::BorderBlockWidth => vec![P::BorderTopWidth, P::BorderBottomWidth],

        P::BorderStyle => vec![
            P::BorderTopStyle,
            P::BorderRightStyle,
            P::BorderBottomStyle,
            P::BorderLeftStyle,
        ],
        P::BorderInlineStyle => {
            if is_rtl {
                vec![P::BorderRightStyle, P::BorderLeftStyle]
            } else {
                vec![P::BorderLeftStyle, P::BorderRightStyle]
            }
        }
        P::BorderBlockStyle => vec![P::BorderTopStyle, P::BorderBottomStyle],

        P::BorderColor => vec![
            P::BorderTopColor,
            P::BorderRightColor,
            P::BorderBottomColor,
            P::BorderLeftColor,
        ],
        P::BorderInlineColor => {
            if is_rtl {
                vec![P::BorderRightColor, P::BorderLeftColor]
            } else {
                vec![P::BorderLeftColor, P::BorderRightColor]
            }
        }
        P::BorderBlockColor => vec![P::BorderTopColor, P::BorderBottomColor],

        P::Border => vec![
            P::BorderTopWidth,
            P::BorderRightWidth,
            P::BorderBottomWidth,
            P::BorderLeftWidth,
            P::BorderTopStyle,
            P::BorderRightStyle,
            P::BorderBottomStyle,
            P::BorderLeftStyle,
            P::BorderTopColor,
            P::BorderRightColor,
            P::BorderBottomColor,
            P::BorderLeftColor,
        ],
        P::BorderTop => vec![P::BorderTopWidth, P::BorderTopStyle, P::BorderTopColor],
        P::BorderRight => vec![
            P::BorderRightWidth,
            P::BorderRightStyle,
            P::BorderRightColor,
        ],
        P::BorderBottom => vec![
            P::BorderBottomWidth,
            P::BorderBottomStyle,
            P::BorderBottomColor,
        ],
        P::BorderLeft => vec![P::BorderLeftWidth, P::BorderLeftStyle, P::BorderLeftColor],
        P::BorderInline => vec![
            P::BorderLeftWidth,
            P::BorderRightWidth,
            P::BorderLeftStyle,
            P::BorderRightStyle,
            P::BorderLeftColor,
            P::BorderRightColor,
        ],
        P::BorderBlock => vec![
            P::BorderTopWidth,
            P::BorderBottomWidth,
            P::BorderTopStyle,
            P::BorderBottomStyle,
            P::BorderTopColor,
            P::BorderBottomColor,
        ],
        P::BorderInlineStart => {
            if is_rtl {
                vec![
                    P::BorderRightWidth,
                    P::BorderRightStyle,
                    P::BorderRightColor,
                ]
            } else {
                vec![P::BorderLeftWidth, P::BorderLeftStyle, P::BorderLeftColor]
            }
        }
        P::BorderInlineEnd => {
            if is_rtl {
                vec![P::BorderLeftWidth, P::BorderLeftStyle, P::BorderLeftColor]
            } else {
                vec![
                    P::BorderRightWidth,
                    P::BorderRightStyle,
                    P::BorderRightColor,
                ]
            }
        }
        P::BorderBlockStart => vec![P::BorderTopWidth, P::BorderTopStyle, P::BorderTopColor],
        P::BorderBlockEnd => vec![
            P::BorderBottomWidth,
            P::BorderBottomStyle,
            P::BorderBottomColor,
        ],

        P::BorderRadius => vec![
            P::BorderTopLeftRadius,
            P::BorderTopRightRadius,
            P::BorderBottomRightRadius,
            P::BorderBottomLeftRadius,
        ],
        P::CornerShape => vec![
            P::CornerTopLeftShape,
            P::CornerTopRightShape,
            P::CornerBottomRightShape,
            P::CornerBottomLeftShape,
        ],

        P::Gap => vec![P::RowGap, P::ColumnGap],
        P::Overflow => vec![P::OverflowX, P::OverflowY],
        P::OverscrollBehavior => vec![P::OverscrollBehaviorX, P::OverscrollBehaviorY],
        P::Flex => vec![P::FlexGrow, P::FlexShrink, P::FlexBasis],
        P::FlexFlow => vec![P::FlexDirection, P::FlexWrap],
        P::PlaceContent => vec![P::AlignContent, P::JustifyContent],
        P::PlaceItems => vec![P::AlignItems, P::JustifyItems],
        P::PlaceSelf => vec![P::AlignSelf, P::JustifySelf],
        P::GridArea => vec![
            P::GridRowStart,
            P::GridColumnStart,
            P::GridRowEnd,
            P::GridColumnEnd,
        ],
        P::GridColumn => vec![P::GridColumnStart, P::GridColumnEnd],
        P::GridRow => vec![P::GridRowStart, P::GridRowEnd],
        P::GridTemplate => vec![
            P::GridTemplateRows,
            P::GridTemplateColumns,
            P::GridTemplateAreas,
        ],
        P::Grid => vec![
            P::GridTemplateRows,
            P::GridTemplateColumns,
            P::GridTemplateAreas,
            P::GridAutoRows,
            P::GridAutoColumns,
            P::GridAutoFlow,
        ],
        P::AnimationRange => vec![P::AnimationRangeStart, P::AnimationRangeEnd],
        P::Mask => vec![
            P::MaskImage,
            P::MaskPosition,
            P::MaskSize,
            P::MaskRepeat,
            P::MaskOrigin,
            P::MaskClip,
            P::MaskComposite,
            P::MaskMode,
        ],
        P::Outline => vec![P::OutlineWidth, P::OutlineStyle, P::OutlineColor],
        P::Background => vec![
            P::BackgroundColor,
            P::BackgroundImage,
            P::BackgroundPositionX,
            P::BackgroundPositionY,
            P::BackgroundSize,
            P::BackgroundRepeat,
            P::BackgroundOrigin,
            P::BackgroundClip,
            P::BackgroundAttachment,
            P::BackgroundBlendMode,
        ],
        P::BackgroundPosition => vec![P::BackgroundPositionX, P::BackgroundPositionY],
        P::Font => vec![
            P::FontStyle,
            P::FontVariantCaps,
            P::FontVariantNumeric,
            P::FontWeight,
            P::FontStretch,
            P::FontSize,
            P::LineHeight,
            P::FontFamily,
            P::FontFeatureSettings,
            P::FontVariationSettings,
        ],
        P::TextDecoration => vec![
            P::TextDecorationLine,
            P::TextDecorationStyle,
            P::TextDecorationColor,
            P::TextDecorationThickness,
        ],
        P::TextWrap => vec![P::TextWrapMode, P::TextWrapStyle],
        P::WhiteSpace => vec![P::WhiteSpaceCollapse, P::TextWrapMode],
        P::Transition => vec![
            P::TransitionProperty,
            P::TransitionDuration,
            P::TransitionTimingFunction,
            P::TransitionDelay,
            P::TransitionBehavior,
        ],
        P::Animation => vec![
            P::AnimationName,
            P::AnimationDuration,
            P::AnimationTimingFunction,
            P::AnimationDelay,
            P::AnimationIterationCount,
            P::AnimationDirection,
            P::AnimationFillMode,
            P::AnimationPlayState,
            P::AnimationTimeline,
            P::AnimationRangeStart,
            P::AnimationRangeEnd,
        ],
        P::ListStyle => vec![P::ListStyleType, P::ListStylePosition, P::ListStyleImage],
        P::Columns => vec![
            P::ColumnWidth,
            P::ColumnCount,
            P::ColumnHeight,
            P::ColumnWrap,
        ],
        P::Container => vec![P::ContainerName, P::ContainerType],
        other => vec![map_logical_longhand(other, dir)],
    }
}

pub(crate) fn space_items(value: &CssValue) -> Cow<'_, [CssValue]> {
    match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => {
            if !items.iter().any(|v| matches!(v, CssValue::Ratio { .. })) {
                return Cow::Borrowed(items.as_slice());
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if let CssValue::Ratio {
                    numerator,
                    denominator,
                } = item
                {
                    out.push(CssValue::Number(*numerator));
                    out.push(CssValue::Delim('/'));
                    out.push(CssValue::Number(*denominator));
                } else {
                    out.push(item.clone());
                }
            }
            Cow::Owned(out)
        }
        CssValue::Ratio {
            numerator,
            denominator,
        } => Cow::Owned(vec![
            CssValue::Number(*numerator),
            CssValue::Delim('/'),
            CssValue::Number(*denominator),
        ]),
        other => Cow::Borrowed(std::slice::from_ref(other)),
    }
}

fn expand_four_sides(
    items: &[CssValue],
    sides: [StandardProperty; 4],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    let [t, r, b, l] = sides;
    match items {
        [a] => Some(vec![
            (t, a.clone()),
            (r, a.clone()),
            (b, a.clone()),
            (l, a.clone()),
        ]),
        [v, h] => Some(vec![
            (t, v.clone()),
            (r, h.clone()),
            (b, v.clone()),
            (l, h.clone()),
        ]),
        [top, h, bot] => Some(vec![
            (t, top.clone()),
            (r, h.clone()),
            (b, bot.clone()),
            (l, h.clone()),
        ]),
        [top, right, bot, left] => Some(vec![
            (t, top.clone()),
            (r, right.clone()),
            (b, bot.clone()),
            (l, left.clone()),
        ]),
        _ => None,
    }
}

fn expand_two_sides(
    items: &[CssValue],
    first: StandardProperty,
    second: StandardProperty,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    match items {
        [a] => Some(vec![(first, a.clone()), (second, a.clone())]),
        [a, b] => Some(vec![(first, a.clone()), (second, b.clone())]),
        _ => None,
    }
}

pub(crate) fn expand_concrete_shorthand(
    prop: StandardProperty,
    value: &CssValue,
    dir: CascadeDirection,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let is_rtl = dir == CascadeDirection::Rtl;
    let items = space_items(value);
    match prop {
        P::Padding => expand_four_sides(
            &items,
            [
                P::PaddingTop,
                P::PaddingRight,
                P::PaddingBottom,
                P::PaddingLeft,
            ],
        ),
        P::PaddingInline => {
            let (s, e) = if is_rtl {
                (P::PaddingRight, P::PaddingLeft)
            } else {
                (P::PaddingLeft, P::PaddingRight)
            };
            expand_two_sides(&items, s, e)
        }
        P::PaddingBlock => expand_two_sides(&items, P::PaddingTop, P::PaddingBottom),

        P::Margin => expand_four_sides(
            &items,
            [P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft],
        ),
        P::MarginInline => {
            let (s, e) = if is_rtl {
                (P::MarginRight, P::MarginLeft)
            } else {
                (P::MarginLeft, P::MarginRight)
            };
            expand_two_sides(&items, s, e)
        }
        P::MarginBlock => expand_two_sides(&items, P::MarginTop, P::MarginBottom),

        P::Inset => expand_four_sides(&items, [P::Top, P::Right, P::Bottom, P::Left]),
        P::InsetInline => {
            let (s, e) = if is_rtl {
                (P::Right, P::Left)
            } else {
                (P::Left, P::Right)
            };
            expand_two_sides(&items, s, e)
        }
        P::InsetBlock => expand_two_sides(&items, P::Top, P::Bottom),

        P::ScrollMargin => expand_four_sides(
            &items,
            [
                P::ScrollMarginTop,
                P::ScrollMarginRight,
                P::ScrollMarginBottom,
                P::ScrollMarginLeft,
            ],
        ),
        P::ScrollMarginInline => {
            let (s, e) = if is_rtl {
                (P::ScrollMarginRight, P::ScrollMarginLeft)
            } else {
                (P::ScrollMarginLeft, P::ScrollMarginRight)
            };
            expand_two_sides(&items, s, e)
        }
        P::ScrollMarginBlock => expand_two_sides(&items, P::ScrollMarginTop, P::ScrollMarginBottom),

        P::ScrollPadding => expand_four_sides(
            &items,
            [
                P::ScrollPaddingTop,
                P::ScrollPaddingRight,
                P::ScrollPaddingBottom,
                P::ScrollPaddingLeft,
            ],
        ),
        P::ScrollPaddingInline => {
            let (s, e) = if is_rtl {
                (P::ScrollPaddingRight, P::ScrollPaddingLeft)
            } else {
                (P::ScrollPaddingLeft, P::ScrollPaddingRight)
            };
            expand_two_sides(&items, s, e)
        }
        P::ScrollPaddingBlock => {
            expand_two_sides(&items, P::ScrollPaddingTop, P::ScrollPaddingBottom)
        }

        P::BorderWidth => expand_four_sides(
            &items,
            [
                P::BorderTopWidth,
                P::BorderRightWidth,
                P::BorderBottomWidth,
                P::BorderLeftWidth,
            ],
        ),
        P::BorderInlineWidth => {
            let (s, e) = if is_rtl {
                (P::BorderRightWidth, P::BorderLeftWidth)
            } else {
                (P::BorderLeftWidth, P::BorderRightWidth)
            };
            expand_two_sides(&items, s, e)
        }
        P::BorderBlockWidth => expand_two_sides(&items, P::BorderTopWidth, P::BorderBottomWidth),

        P::BorderStyle => expand_four_sides(
            &items,
            [
                P::BorderTopStyle,
                P::BorderRightStyle,
                P::BorderBottomStyle,
                P::BorderLeftStyle,
            ],
        ),
        P::BorderInlineStyle => {
            let (s, e) = if is_rtl {
                (P::BorderRightStyle, P::BorderLeftStyle)
            } else {
                (P::BorderLeftStyle, P::BorderRightStyle)
            };
            expand_two_sides(&items, s, e)
        }
        P::BorderBlockStyle => expand_two_sides(&items, P::BorderTopStyle, P::BorderBottomStyle),

        P::BorderColor => expand_four_sides(
            &items,
            [
                P::BorderTopColor,
                P::BorderRightColor,
                P::BorderBottomColor,
                P::BorderLeftColor,
            ],
        ),
        P::BorderInlineColor => {
            let (s, e) = if is_rtl {
                (P::BorderRightColor, P::BorderLeftColor)
            } else {
                (P::BorderLeftColor, P::BorderRightColor)
            };
            expand_two_sides(&items, s, e)
        }
        P::BorderBlockColor => expand_two_sides(&items, P::BorderTopColor, P::BorderBottomColor),

        P::Border
        | P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
        | P::BorderInline
        | P::BorderBlock
        | P::BorderInlineStart
        | P::BorderInlineEnd
        | P::BorderBlockStart
        | P::BorderBlockEnd => expand_border_shorthand(prop, &items, dir),

        P::BorderRadius => {
            // 校验可选单一 `/` 两侧半径分量（每侧 1..=4 个合法非负长度/百分比），保留水平/垂直椭圆半径。
            let mut slash_positions = items
                .iter()
                .enumerate()
                .filter_map(|(i, v)| matches!(v, CssValue::Delim('/')).then_some(i));
            let first_slash = slash_positions.next();
            if slash_positions.next().is_some() {
                return None;
            }
            let corners = [
                P::BorderTopLeftRadius,
                P::BorderTopRightRadius,
                P::BorderBottomRightRadius,
                P::BorderBottomLeftRadius,
            ];
            if let Some(si) = first_slash {
                let left = &items[..si];
                let right = &items[si + 1..];
                if left.is_empty()
                    || left.len() > 4
                    || right.is_empty()
                    || right.len() > 4
                    || !left.iter().all(is_valid_radius_item)
                    || !right.iter().all(is_valid_radius_item)
                {
                    return None;
                }
                let hx = expand_four_sides(left, corners)?;
                let vy = expand_four_sides(right, corners)?;
                Some(
                    hx.into_iter()
                        .zip(vy)
                        .map(|((prop_c, x), (_, y))| {
                            (
                                prop_c,
                                CssValue::List {
                                    separator: ListSeparator::Space,
                                    items: vec![x, y],
                                },
                            )
                        })
                        .collect(),
                )
            } else {
                if items.is_empty() || items.len() > 4 || !items.iter().all(is_valid_radius_item) {
                    return None;
                }
                expand_four_sides(&items, corners)
            }
        }
        P::CornerShape => {
            if items.is_empty()
                || items.len() > 4
                || !items
                    .iter()
                    .all(|v| super::corner_shape::is_valid_corner_shape_item(v, true))
            {
                return None;
            }
            expand_four_sides(
                &items,
                [
                    P::CornerTopLeftShape,
                    P::CornerTopRightShape,
                    P::CornerBottomRightShape,
                    P::CornerBottomLeftShape,
                ],
            )
        }

        P::Gap => expand_two_sides(&items, P::RowGap, P::ColumnGap),
        P::Overflow => expand_two_sides(&items, P::OverflowX, P::OverflowY),
        P::OverscrollBehavior => {
            expand_two_sides(&items, P::OverscrollBehaviorX, P::OverscrollBehaviorY)
        }
        P::PlaceContent => expand_place_shorthand(&items, P::AlignContent, P::JustifyContent),
        P::PlaceItems => expand_place_shorthand(&items, P::AlignItems, P::JustifyItems),
        P::PlaceSelf => expand_place_shorthand(&items, P::AlignSelf, P::JustifySelf),

        P::Flex => expand_flex_shorthand(&items),
        P::FlexFlow => expand_flex_flow(&items),
        P::GridArea => expand_grid_area(&items),
        P::GridColumn => expand_grid_line_shorthand(&items, P::GridColumnStart, P::GridColumnEnd),
        P::GridRow => expand_grid_line_shorthand(&items, P::GridRowStart, P::GridRowEnd),
        P::GridTemplate => expand_grid_template(&items),
        P::Grid => expand_grid_shorthand(&items),
        P::AnimationRange => expand_animation_range(value),
        P::Mask => expand_mask_shorthand(value),
        P::Outline => expand_outline_shorthand(&items),
        P::Background => expand_background_shorthand(value),
        P::BackgroundPosition => expand_background_position(value),
        P::TextDecoration => expand_text_decoration(&items),
        P::TextWrap => expand_text_wrap(&items),
        P::WhiteSpace => expand_white_space(&items),
        P::Transition => expand_transition_shorthand(value),
        P::Animation => expand_animation_shorthand(value),
        P::ListStyle => expand_list_style(&items),
        P::Columns => expand_columns(&items),
        P::Container => expand_container(&items),
        P::Font => expand_font_shorthand(value),
        _ => None,
    }
}

fn is_valid_radius_item(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite()
                && *value >= 0.0
                && !matches!(
                    unit,
                    Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad | Unit::Ms | Unit::S | Unit::Fr
                )
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(_) => true,
        _ => false,
    }
}
