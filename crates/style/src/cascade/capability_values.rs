//! S01 能力矩阵的属性值级与简写分量校验。
//!
//! 本模块对 [`super::capability::CapabilityMatrix::CURRENT`] 放行的全部 S01 标准属性执行
//! 闭默认（fail-closed）值文法校验，确保不会有 S01 渲染器无法表达的简写分量、多值列表、
//! 枚举外关键字或类型错误值绕过解析期门禁。

use zenui_css_value_parse::value::{CssValue, CssWideKeyword, ListSeparator};

use super::capability::{CapabilityError, CapabilityStatus};
pub(super) use super::capability_calc::{
    TimingStatus, as_ident_lower, classify_timing_function,
    function_first_arg_numbers_are_integers, is_angle_value, is_border_width_token, is_color_value,
    is_finite_calc_number, is_finite_number, is_integer_value, is_length_percentage,
    is_length_unit, is_length_value, is_non_negative_length_percentage,
    is_non_negative_length_value, is_number_or_percentage, is_time_unit, space_items,
    top_level_numbers_are_integers,
};
use super::capability_motion::check_s06_motion_property;
use super::capability_paint::{
    check_s01_background, check_s01_border_color, check_s01_border_radius,
    check_s01_border_width_list, check_s01_box_shadow, check_s01_grid_placement,
    check_s01_grid_tracks, check_s01_rotate, check_s01_scale, check_s01_stroke_shorthand,
    check_s01_stroke_style_only, check_s01_transform, check_s01_translate,
};
use super::capability_s03::{
    check_s03_background_box, check_s03_background_image, check_s03_background_position,
    check_s03_background_position_axis, check_s03_background_repeat, check_s03_background_size,
    check_s03_border_color_list, check_s03_border_corner_radius, check_s03_content,
    check_s03_font_stretch, check_s03_font_style, check_s03_font_variant_numeric,
    check_s03_line_clamp, check_s03_optional_color, check_s03_text_decoration_thickness,
    check_s03_text_shadow, check_s03_text_underline_offset, check_s03_transform_origin,
};
use super::capability_s04::{
    check_s04_clip_path, check_s04_isolation, check_s04_pointer_events, check_s04_user_select,
};
use super::capability_s05::{
    check_s05_background_blend_mode, check_s05_filter, check_s05_mix_blend_mode,
};
use super::capability_s08::{
    check_s08_font_feature_settings, check_s08_font_shorthand, check_s08_font_size,
    check_s08_font_smoothing, check_s08_font_variant_caps, check_s08_font_variation_settings,
    check_s08_hyphens, check_s08_tab_size, check_s08_text_align, check_s08_text_indent,
    check_s08_text_overflow, check_s08_text_transform, check_s08_text_wrap,
    check_s08_text_wrap_style, check_s08_white_space, check_s08_white_space_collapse,
    check_s08_word_spacing,
};
use super::capability_s09::{
    check_s09_backdrop_filter, check_s09_mask_clip, check_s09_mask_composite, check_s09_mask_image,
    check_s09_mask_mode, check_s09_mask_origin, check_s09_mask_position, check_s09_mask_repeat,
    check_s09_mask_shorthand, check_s09_mask_size,
};
use super::capability_values_sizing::{
    SizeKind, check_s01_aspect_ratio, check_s01_flex, check_s01_font_weight, check_s01_gap,
    check_s01_line_height, check_s01_size, check_s02_color_scheme, check_s02_font_family,
    check_s02_grid_template_areas, check_s02_grid_template_or_grid, check_s02_place_shorthand,
};
use super::containment_types::{check_all_value, check_contain_value, check_will_change_value};
use super::corner_shape::check_s01_corner_shape;
use super::property::StandardProperty;
use super::scroll_types::check_scroll_property_value;

pub(super) fn unsupported_impl(
    prop_name: &str,
    raw_value: &str,
    reason: &'static str,
    suggestion: &'static str,
) -> CapabilityError {
    let prop_diag = super::property_syntax::truncate_diag_text(prop_name, 128);
    let val_diag = super::property_syntax::truncate_diag_text(raw_value, 128);
    CapabilityError::new(
        format!("{prop_diag}: {val_diag}"),
        CapabilityStatus::Unsupported { reason, suggestion },
    )
}

macro_rules! unsupported {
    ($prop:expr, $raw:expr, $reason:expr, $suggestion:expr $(,)?) => {
        crate::cascade::capability_values::unsupported_impl(
            $prop,
            $raw,
            crate::cascade::capability::cap_reason!($reason),
            crate::cascade::capability::cap_hint!($suggestion),
        )
    };
}
pub(super) use unsupported;

fn check_keyword_allowlist_impl(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    allowed: &[&str],
    reason: &'static str,
    suggestion: &'static str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value)
        && allowed.contains(&kw.as_str())
    {
        return Ok(());
    }
    Err(unsupported_impl(prop_name, raw_value, reason, suggestion))
}

macro_rules! check_keyword_allowlist {
    ($prop:expr, $val:expr, $raw:expr, $allowed:expr, $reason:expr, $suggestion:expr $(,)?) => {
        check_keyword_allowlist_impl(
            $prop,
            $val,
            $raw,
            $allowed,
            crate::cascade::capability::cap_reason!($reason),
            crate::cascade::capability::cap_hint!($suggestion),
        )
    };
}

fn check_length_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
    allow_auto: bool,
    allow_percent: bool,
    non_negative: bool,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "expected a valid CSS length value",
            "provide 1 to 4 space-separated lengths or percentages",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "unexpected number of length components",
            "provide a valid number of CSS length components for this property",
        ));
    }
    for item in items {
        let ok = match (allow_percent, non_negative) {
            (true, true) => is_non_negative_length_percentage(item),
            (true, false) => is_length_percentage(item),
            (false, true) => is_non_negative_length_value(item),
            (false, false) => is_length_value(item),
        } || (allow_auto && as_ident_lower(item).as_deref() == Some("auto"));
        if !ok {
            return Err(unsupported!(
                prop_name,
                raw_value,
                if non_negative {
                    "invalid or negative CSS length component"
                } else {
                    "invalid CSS length component"
                },
                "use a CSS length (e.g. `8px`, `1rem`, `50%`, `0`, `calc(...)`) or `var(--...)`",
            ));
        }
    }
    Ok(())
}

/// 对全部 `Supported` 标准属性执行闭默认（fail-closed）值级与简写分量准入检查。
pub(super) fn check_property_value(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let prop_name = prop.css_name();
    // 若 CSS 初始值本身被门禁排除（`Unsupported` 或 `Deferred`），在解析期阻断静态必落入初始值的
    // CSS-wide 关键字；上下文相关的 `revert-layer`、`inherit` 与继承属性 `cursor` 的 `unset`/`revert`
    // 在 resolve 期落定后复核。
    if let CssValue::Wide(kw) = value {
        let resets_to_initial = matches!(
            kw,
            CssWideKeyword::Initial | CssWideKeyword::Unset | CssWideKeyword::Revert
        );
        match prop {
            StandardProperty::Display if resets_to_initial => {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "CSS initial `display` is `inline`, which is unsupported in ZenUI; `initial`, `unset`, and `revert` cannot bypass the display gate",
                    "use `display: block`, `flow-root`, `flex` (or `flex w-fit`), `grid`, `none`, or `revert-layer`",
                ));
            }
            _ => return Ok(()),
        }
    }
    // 按 CSS Custom Properties 1 与 parse/resolve 阶段分离契约：
    // 任意 `var(--name[, fallback])` 在解析期均保留为符号引用（即使 fallback 为任意 `<declaration-value>`），
    // 代入后值域校验与计算值阶段失效（IACVT）归属 resolve 阶段。
    if matches!(value, CssValue::Var { .. }) {
        return Ok(());
    }

    use StandardProperty as P;
    match prop {
        P::Display => check_s01_display(value, raw_value),
        P::Position => check_s01_position(value, raw_value),
        P::Direction => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["ltr", "rtl"],
            "`direction` only accepts `ltr` or `rtl`",
            "use `ltr` or `rtl`",
        ),
        P::BoxSizing => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["border-box", "content-box"],
            "`box-sizing` only accepts `border-box` or `content-box`",
            "use `border-box` or `content-box`",
        ),
        P::Visibility => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["visible", "hidden", "collapse"],
            "`visibility` only accepts `visible`, `hidden`, or `collapse`",
            "use `visible`, `hidden`, or `collapse`",
        ),
        P::Float => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["none", "left", "right", "inline-start", "inline-end"],
            "unsupported `float` value",
            "use `none`, `left`, `right`, `inline-start`, or `inline-end`",
        ),
        P::Clear => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "none",
                "left",
                "right",
                "both",
                "inline-start",
                "inline-end",
            ],
            "unsupported `clear` value",
            "use `none`, `left`, `right`, `both`, `inline-start`, or `inline-end`",
        ),
        P::Order => {
            if is_integer_value(value) && top_level_numbers_are_integers(raw_value) {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`order` expects a CSS integer",
                    "use an integer such as `-1`, `0`, or `2`",
                ))
            }
        }
        P::FontFamily => check_s02_font_family(value, raw_value),
        P::ColorScheme => check_s02_color_scheme(value, raw_value),
        P::ScrollbarWidth => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["auto", "thin", "none"],
            "`scrollbar-width` only accepts `auto`, `thin`, or `none`",
            "use `auto`, `thin`, or `none`",
        ),
        P::ContainerType => check_s01_container_type(prop_name, value, raw_value),
        P::ContainerName => check_s01_container_name(value, raw_value),
        P::Container => check_s01_container_shorthand(value, raw_value),
        P::Cursor => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "auto",
                "default",
                "none",
                "help",
                "pointer",
                "progress",
                "wait",
                "crosshair",
                "text",
                "vertical-text",
                "move",
                "no-drop",
                "not-allowed",
                "grab",
                "grabbing",
                "all-scroll",
                "col-resize",
                "row-resize",
                "n-resize",
                "e-resize",
                "s-resize",
                "w-resize",
                "ne-resize",
                "nw-resize",
                "se-resize",
                "sw-resize",
                "ew-resize",
                "ns-resize",
                "nesw-resize",
                "nwse-resize",
                "zoom-in",
                "zoom-out",
            ],
            "cursor value is outside ZenUI's supported CSS cursor vocabulary",
            "use a standard CSS cursor keyword such as `auto`, `default`, `pointer`, `text`, `grab`, `grabbing`, `ew-resize`, `ns-resize`, `col-resize`, `row-resize`, or `not-allowed`",
        ),
        P::TextAlign => check_s08_text_align(value, raw_value),
        P::TextWrap | P::TextWrapMode => check_s08_text_wrap(prop_name, value, raw_value),
        P::TextWrapStyle => check_s08_text_wrap_style(value, raw_value),
        P::TextOverflow => check_s08_text_overflow(value, raw_value),
        P::WhiteSpace => check_s08_white_space(value, raw_value),
        P::WhiteSpaceCollapse => check_s08_white_space_collapse(value, raw_value),
        P::TabSize => check_s08_tab_size(value, raw_value),
        P::TextIndent => check_s08_text_indent(value, raw_value),
        P::WordSpacing => check_s08_word_spacing(value, raw_value),
        P::TextTransform => check_s08_text_transform(value, raw_value),
        P::Hyphens => check_s08_hyphens(value, raw_value),
        P::Font => check_s08_font_shorthand(value, raw_value),
        P::FontVariantCaps => check_s08_font_variant_caps(value, raw_value),
        P::FontFeatureSettings => check_s08_font_feature_settings(value, raw_value),
        P::FontVariationSettings => check_s08_font_variation_settings(value, raw_value),
        P::WebkitFontSmoothing => check_s08_font_smoothing(value, raw_value),
        P::WordBreak => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["normal", "break-all", "keep-all"],
            "unsupported `word-break` value in S01",
            "use `normal`, `break-all`, or `keep-all`",
        ),
        P::OverflowWrap => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["normal", "break-word", "anywhere"],
            "unsupported `overflow-wrap` value in S01",
            "use `normal`, `break-word`, or `anywhere`",
        ),
        P::TextDecoration | P::TextDecorationLine => {
            check_s01_text_decoration(prop_name, value, raw_value)
        }
        P::Overflow => check_s01_overflow(prop_name, value, raw_value, 2),
        P::OverflowX | P::OverflowY | P::OverflowInline | P::OverflowBlock => {
            check_s01_overflow(prop_name, value, raw_value, 1)
        }
        P::FlexDirection => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["row", "row-reverse", "column", "column-reverse"],
            "invalid `flex-direction` value",
            "use `row`, `row-reverse`, `column`, or `column-reverse`",
        ),
        P::FlexWrap => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["nowrap", "wrap", "wrap-reverse"],
            "invalid `flex-wrap` value",
            "use `nowrap`, `wrap`, or `wrap-reverse`",
        ),
        P::AlignContent => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "normal",
                "stretch",
                "center",
                "start",
                "end",
                "flex-start",
                "flex-end",
                "flow-start",
                "flow-end",
                "space-between",
                "space-around",
                "space-evenly",
            ],
            "unsupported `align-content` value",
            "use `normal`, `stretch`, `center`, `start`, `end`, `flex-start`, `flex-end`, `space-between`, `space-around`, or `space-evenly`",
        ),
        P::AlignItems => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "normal",
                "stretch",
                "center",
                "start",
                "end",
                "self-start",
                "self-end",
                "flex-start",
                "flex-end",
                "flow-start",
                "flow-end",
                "baseline",
            ],
            "unsupported `align-items` value",
            "use `normal`, `stretch`, `center`, `start`, `end`, `self-start`, `self-end`, `flex-start`, `flex-end`, or `baseline`",
        ),
        P::JustifyContent => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "normal",
                "start",
                "end",
                "flex-start",
                "flex-end",
                "flow-start",
                "flow-end",
                "center",
                "left",
                "right",
                "space-between",
                "space-around",
                "space-evenly",
                "stretch",
            ],
            "unsupported `justify-content` value",
            "use `flex-start`, `flex-end`, `center`, `space-between`, `space-around`, `space-evenly`, or `stretch`",
        ),
        P::JustifyItems => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "normal",
                "stretch",
                "center",
                "start",
                "end",
                "self-start",
                "self-end",
                "flex-start",
                "flex-end",
                "flow-start",
                "flow-end",
                "left",
                "right",
                "baseline",
            ],
            "unsupported `justify-items` value",
            "use `normal`, `stretch`, `center`, `start`, `end`, `self-start`, `self-end`, `flex-start`, `flex-end`, `left`, `right`, or `baseline`",
        ),
        P::AlignSelf => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "auto",
                "normal",
                "start",
                "end",
                "self-start",
                "self-end",
                "flex-start",
                "flex-end",
                "flow-start",
                "flow-end",
                "center",
                "stretch",
                "baseline",
            ],
            "unsupported `align-self` value",
            "use `auto`, `normal`, `start`, `end`, `self-start`, `self-end`, `flex-start`, `flex-end`, `center`, `stretch`, or `baseline`",
        ),
        P::JustifySelf => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "auto",
                "normal",
                "start",
                "end",
                "self-start",
                "self-end",
                "flex-start",
                "flex-end",
                "flow-start",
                "flow-end",
                "left",
                "right",
                "center",
                "stretch",
                "baseline",
            ],
            "unsupported `justify-self` value",
            "use `auto`, `normal`, `start`, `end`, `self-start`, `self-end`, `flex-start`, `flex-end`, `left`, `right`, `center`, `stretch`, or `baseline`",
        ),
        P::PlaceContent => check_s02_place_shorthand(
            prop_name,
            value,
            raw_value,
            P::AlignContent,
            P::JustifyContent,
        ),
        P::PlaceItems => {
            check_s02_place_shorthand(prop_name, value, raw_value, P::AlignItems, P::JustifyItems)
        }
        P::PlaceSelf => {
            check_s02_place_shorthand(prop_name, value, raw_value, P::AlignSelf, P::JustifySelf)
        }
        P::GridAutoFlow => check_s01_grid_auto_flow(value, raw_value),
        P::ObjectFit => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["contain", "cover", "fill", "none", "scale-down"],
            "invalid `object-fit` value",
            "use `contain`, `cover`, `fill`, `none`, or `scale-down`",
        ),
        P::ObjectPosition => check_s01_object_position(value, raw_value),
        P::Width | P::Height | P::InlineSize | P::BlockSize => {
            check_s01_size(prop_name, value, raw_value, SizeKind::Primary)
        }
        P::MinWidth | P::MinHeight | P::MinInlineSize | P::MinBlockSize => {
            check_s01_size(prop_name, value, raw_value, SizeKind::Min)
        }
        P::MaxWidth | P::MaxHeight | P::MaxInlineSize | P::MaxBlockSize => {
            check_s01_size(prop_name, value, raw_value, SizeKind::Max)
        }
        P::FlexBasis => check_s01_size(prop_name, value, raw_value, SizeKind::FlexBasis),
        P::Flex => check_s01_flex(value, raw_value),
        P::FlexGrow | P::FlexShrink => {
            if matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
            {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "expected a non-negative number",
                    "provide a non-negative number such as `0` or `1`",
                ))
            }
        }
        P::AspectRatio => check_s01_aspect_ratio(value, raw_value),
        P::ZIndex => {
            if as_ident_lower(value).as_deref() == Some("auto")
                || (is_integer_value(value) && top_level_numbers_are_integers(raw_value))
            {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`z-index` expects an integer or `auto`",
                    "use an integer (e.g. `10`) or `auto`",
                ))
            }
        }
        P::Inset => check_length_list(prop_name, value, raw_value, 4, true, true, false),
        P::InsetInline | P::InsetBlock => {
            check_length_list(prop_name, value, raw_value, 2, true, true, false)
        }
        P::InsetInlineStart
        | P::InsetInlineEnd
        | P::InsetBlockStart
        | P::InsetBlockEnd
        | P::Top
        | P::Right
        | P::Bottom
        | P::Left => check_length_list(prop_name, value, raw_value, 1, true, true, false),
        P::Margin => check_length_list(prop_name, value, raw_value, 4, true, true, false),
        P::MarginInline | P::MarginBlock => {
            check_length_list(prop_name, value, raw_value, 2, true, true, false)
        }
        P::MarginInlineStart
        | P::MarginInlineEnd
        | P::MarginBlockStart
        | P::MarginBlockEnd
        | P::MarginTop
        | P::MarginRight
        | P::MarginBottom
        | P::MarginLeft => check_length_list(prop_name, value, raw_value, 1, true, true, false),
        P::Padding => check_length_list(prop_name, value, raw_value, 4, false, true, true),
        P::PaddingInline | P::PaddingBlock => {
            check_length_list(prop_name, value, raw_value, 2, false, true, true)
        }
        P::PaddingInlineStart
        | P::PaddingInlineEnd
        | P::PaddingBlockStart
        | P::PaddingBlockEnd
        | P::PaddingTop
        | P::PaddingRight
        | P::PaddingBottom
        | P::PaddingLeft => check_length_list(prop_name, value, raw_value, 1, false, true, true),
        P::Gap => check_s01_gap(prop_name, value, raw_value, 2),
        P::ColumnGap | P::RowGap => check_s01_gap(prop_name, value, raw_value, 1),
        P::FontSize => check_s08_font_size(value, raw_value),
        P::LineHeight => check_s01_line_height(value, raw_value),
        P::FontWeight => check_s01_font_weight(value, raw_value),
        P::LetterSpacing => {
            if as_ident_lower(value).as_deref() == Some("normal") || is_length_value(value) {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`letter-spacing` expects a CSS length or `normal`",
                    "use `normal` or a length such as `0.05em`",
                ))
            }
        }
        P::Opacity => {
            if is_number_or_percentage(value) {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`opacity` expects a number or percentage",
                    "use a number in `0..=1` or a percentage such as `50%`",
                ))
            }
        }
        P::Color | P::BackgroundColor => {
            if is_color_value(value) {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "expected a single CSS color value",
                    "use a hex/named/oklch/rgb/hsl/`color-mix()` color, `currentColor`, or `var(--...)`",
                ))
            }
        }
        P::OutlineColor => {
            if is_color_value(value) {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "expected a single CSS color value",
                    "use a hex/named/oklch/rgb/hsl/`color-mix()` color, `currentColor`, or `var(--...)`",
                ))
            }
        }
        P::BorderColor => check_s01_border_color(value, raw_value),
        P::BorderInlineColor | P::BorderBlockColor => {
            check_s03_border_color_list(prop_name, value, raw_value, 2)
        }
        P::BorderInlineStartColor
        | P::BorderInlineEndColor
        | P::BorderBlockStartColor
        | P::BorderBlockEndColor
        | P::BorderTopColor
        | P::BorderRightColor
        | P::BorderBottomColor
        | P::BorderLeftColor
        | P::TextDecorationColor => check_s03_border_color_list(prop_name, value, raw_value, 1),
        P::BorderRadius => check_s01_border_radius(value, raw_value),
        P::BorderStartStartRadius
        | P::BorderStartEndRadius
        | P::BorderEndEndRadius
        | P::BorderEndStartRadius
        | P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => check_s03_border_corner_radius(prop_name, value, raw_value),
        P::CornerShape => check_s01_corner_shape(prop_name, value, raw_value, 4),
        P::CornerStartStartShape
        | P::CornerStartEndShape
        | P::CornerEndEndShape
        | P::CornerEndStartShape
        | P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape => check_s01_corner_shape(prop_name, value, raw_value, 1),
        P::BorderStyle => check_s01_stroke_style_only(prop_name, value, raw_value, 4),
        P::BorderInlineStyle | P::BorderBlockStyle => {
            check_s01_stroke_style_only(prop_name, value, raw_value, 2)
        }
        P::BorderInlineStartStyle
        | P::BorderInlineEndStyle
        | P::BorderBlockStartStyle
        | P::BorderBlockEndStyle
        | P::BorderTopStyle
        | P::BorderRightStyle
        | P::BorderBottomStyle
        | P::BorderLeftStyle
        | P::OutlineStyle => check_s01_stroke_style_only(prop_name, value, raw_value, 1),
        P::Border
        | P::BorderInline
        | P::BorderBlock
        | P::BorderInlineStart
        | P::BorderInlineEnd
        | P::BorderBlockStart
        | P::BorderBlockEnd
        | P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
        | P::Outline => check_s01_stroke_shorthand(prop_name, value, raw_value),
        P::Content => check_s03_content(value, raw_value),
        P::BackgroundImage => check_s03_background_image(value, raw_value),
        P::BackgroundSize => check_s03_background_size(value, raw_value),
        P::BackgroundPosition => check_s03_background_position(value, raw_value),
        P::BackgroundPositionX => {
            check_s03_background_position_axis(prop_name, value, raw_value, true)
        }
        P::BackgroundPositionY => {
            check_s03_background_position_axis(prop_name, value, raw_value, false)
        }
        P::BackgroundRepeat => check_s03_background_repeat(value, raw_value),
        P::BackgroundOrigin => check_s03_background_box(prop_name, value, raw_value, false),
        P::BackgroundClip => check_s03_background_box(prop_name, value, raw_value, true),
        P::TransformOrigin => check_s03_transform_origin(value, raw_value),
        P::TransformBox => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "content-box",
                "border-box",
                "fill-box",
                "stroke-box",
                "view-box",
            ],
            "unsupported `transform-box` value",
            "use `content-box`, `border-box`, `fill-box`, `stroke-box`, or `view-box`",
        ),
        P::Fill | P::Stroke => check_s03_optional_color(prop_name, value, raw_value, "none"),
        P::CaretColor | P::AccentColor => {
            check_s03_optional_color(prop_name, value, raw_value, "auto")
        }
        P::ImageRendering => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &[
                "auto",
                "smooth",
                "high-quality",
                "crisp-edges",
                "pixelated",
                "-webkit-optimize-contrast",
            ],
            "unsupported `image-rendering` value",
            "use `auto`, `smooth`, `high-quality`, `crisp-edges`, or `pixelated`",
        ),
        P::ForcedColorAdjust => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["auto", "none", "preserve-parent-color"],
            "unsupported `forced-color-adjust` value",
            "use `auto`, `none`, or `preserve-parent-color`",
        ),
        P::FontStyle => check_s03_font_style(value, raw_value),
        P::FontStretch => check_s03_font_stretch(value, raw_value),
        P::FontVariantNumeric => check_s03_font_variant_numeric(value, raw_value),
        P::TextShadow => check_s03_text_shadow(value, raw_value),
        P::TextDecorationStyle => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["solid", "double", "dotted", "dashed", "wavy"],
            "unsupported `text-decoration-style` value",
            "use `solid`, `double`, `dotted`, `dashed`, or `wavy`",
        ),
        P::TextDecorationThickness => check_s03_text_decoration_thickness(value, raw_value),
        P::TextUnderlineOffset => check_s03_text_underline_offset(value, raw_value),
        P::WebkitLineClamp => check_s03_line_clamp(value, raw_value),
        P::WebkitBoxOrient => check_keyword_allowlist!(
            prop_name,
            value,
            raw_value,
            &["horizontal", "vertical", "inline-axis", "block-axis"],
            "unsupported `-webkit-box-orient` value",
            "use `horizontal`, `vertical`, `inline-axis`, or `block-axis`",
        ),
        P::Isolation => check_s04_isolation(value, raw_value),
        P::PointerEvents => check_s04_pointer_events(value, raw_value),
        P::UserSelect | P::WebkitUserSelect => check_s04_user_select(prop_name, value, raw_value),
        P::ClipPath => check_s04_clip_path(value, raw_value),
        P::BorderWidth => check_s01_border_width_list(prop_name, value, raw_value, 4),
        P::BorderInlineWidth | P::BorderBlockWidth => {
            check_s01_border_width_list(prop_name, value, raw_value, 2)
        }
        P::BorderInlineStartWidth
        | P::BorderInlineEndWidth
        | P::BorderBlockStartWidth
        | P::BorderBlockEndWidth
        | P::BorderTopWidth
        | P::BorderRightWidth
        | P::BorderBottomWidth
        | P::BorderLeftWidth
        | P::OutlineWidth => check_s01_border_width_list(prop_name, value, raw_value, 1),
        P::OutlineOffset => check_length_list(prop_name, value, raw_value, 1, false, false, false),
        P::StrokeWidth => {
            if is_non_negative_length_percentage(value)
                || matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
            {
                Ok(())
            } else {
                Err(unsupported!(
                    prop_name,
                    raw_value,
                    "`stroke-width` expects a non-negative number, length, or percentage",
                    "use a non-negative numeric or length stroke width such as `2` or `1.5px`",
                ))
            }
        }
        P::Background => check_s01_background(value, raw_value),
        P::BackgroundBlendMode => check_s05_background_blend_mode(value, raw_value),
        P::BoxShadow => check_s01_box_shadow(value, raw_value),
        P::Filter => check_s05_filter(value, raw_value),
        P::BackdropFilter => check_s09_backdrop_filter(value, raw_value),
        P::Mask => check_s09_mask_shorthand(value, raw_value),
        P::MaskImage => check_s09_mask_image(value, raw_value),
        P::MaskComposite => check_s09_mask_composite(value, raw_value),
        P::MaskMode => check_s09_mask_mode(value, raw_value),
        P::MaskSize => check_s09_mask_size(value, raw_value),
        P::MaskClip => check_s09_mask_clip(value, raw_value),
        P::MaskPosition => check_s09_mask_position(value, raw_value),
        P::MaskRepeat => check_s09_mask_repeat(value, raw_value),
        P::MaskOrigin => check_s09_mask_origin(value, raw_value),
        P::ScrollSnapType
        | P::ScrollSnapAlign
        | P::ScrollSnapStop
        | P::ScrollMargin
        | P::ScrollMarginInline
        | P::ScrollMarginBlock
        | P::ScrollMarginInlineStart
        | P::ScrollMarginInlineEnd
        | P::ScrollMarginBlockStart
        | P::ScrollMarginBlockEnd
        | P::ScrollMarginTop
        | P::ScrollMarginRight
        | P::ScrollMarginBottom
        | P::ScrollMarginLeft
        | P::ScrollPadding
        | P::ScrollPaddingInline
        | P::ScrollPaddingBlock
        | P::ScrollPaddingInlineStart
        | P::ScrollPaddingInlineEnd
        | P::ScrollPaddingBlockStart
        | P::ScrollPaddingBlockEnd
        | P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft
        | P::ScrollbarColor
        | P::ScrollbarGutter
        | P::OverscrollBehavior
        | P::OverscrollBehaviorInline
        | P::OverscrollBehaviorBlock
        | P::OverscrollBehaviorX
        | P::OverscrollBehaviorY
        | P::ScrollBehavior => check_scroll_property_value(prop, value, raw_value),
        P::Contain => check_contain_value(value, raw_value),
        P::WillChange => check_will_change_value(value, raw_value),
        P::All => check_all_value(value, raw_value),
        P::MixBlendMode => check_s05_mix_blend_mode(value, raw_value),
        P::Transform => check_s01_transform(value, raw_value),
        P::Translate => check_s01_translate(value, raw_value),
        P::Scale => check_s01_scale(value, raw_value),
        P::Rotate => check_s01_rotate(value, raw_value),
        P::TransitionProperty
        | P::TransitionDuration
        | P::TransitionDelay
        | P::TransitionBehavior
        | P::TransitionTimingFunction
        | P::Transition
        | P::Animation
        | P::AnimationName
        | P::AnimationDuration
        | P::AnimationDelay
        | P::AnimationTimingFunction
        | P::AnimationIterationCount
        | P::AnimationDirection
        | P::AnimationFillMode
        | P::AnimationPlayState => check_s06_motion_property(prop, value, raw_value),
        P::FlexFlow => check_s01_flex_flow(value, raw_value),
        P::GridArea => check_s01_grid_placement(prop_name, value, raw_value, 3),
        P::GridColumn | P::GridRow => check_s01_grid_placement(prop_name, value, raw_value, 1),
        P::GridColumnStart | P::GridColumnEnd | P::GridRowStart | P::GridRowEnd => {
            check_s01_grid_placement(prop_name, value, raw_value, 0)
        }
        P::GridTemplateAreas => check_s02_grid_template_areas(value, raw_value),
        P::GridTemplate => check_s02_grid_template_or_grid(prop, value, raw_value, false),
        P::Grid => check_s02_grid_template_or_grid(prop, value, raw_value, true),
        P::GridTemplateColumns | P::GridTemplateRows => {
            check_s01_grid_tracks(prop_name, value, raw_value, true)
        }
        P::GridAutoColumns | P::GridAutoRows => {
            check_s01_grid_tracks(prop_name, value, raw_value, false)
        }
        // 所有 S01 `Supported` 标准属性都必须在上方显式校验；此处闭默认拒绝，防止后续步骤遗漏值校验器。
        _ => Err(unsupported!(
            prop_name,
            raw_value,
            "missing S01 value validator for property",
            "register an explicit value validator in the S01 capability matrix",
        )),
    }
}

fn check_s01_flex_flow(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if matches!(value, CssValue::Var { .. }) {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "flex-flow",
            raw_value,
            "invalid `flex-flow` value",
            "use `<flex-direction>` and/or `<flex-wrap>` (e.g. `column wrap`)",
        ));
    };
    if items.is_empty() || items.len() > 2 {
        return Err(unsupported!(
            "flex-flow",
            raw_value,
            "invalid `flex-flow` value",
            "use `<flex-direction>` and/or `<flex-wrap>` (e.g. `column wrap`)",
        ));
    }
    let (mut seen_dir, mut seen_wrap) = (false, false);
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        match as_ident_lower(item).as_deref() {
            Some("row" | "row-reverse" | "column" | "column-reverse") if !seen_dir => {
                seen_dir = true;
            }
            Some("nowrap" | "wrap" | "wrap-reverse") if !seen_wrap => {
                seen_wrap = true;
            }
            _ => {
                return Err(unsupported!(
                    "flex-flow",
                    raw_value,
                    "invalid `flex-flow` keyword",
                    "use `<flex-direction>` (`row`/`column`) and/or `<flex-wrap>` (`nowrap`/`wrap`)",
                ));
            }
        }
    }
    Ok(())
}

fn check_s01_display(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(
            kw.as_str(),
            "block" | "flow" | "flow-root" | "flex" | "grid" | "none" | "-webkit-box"
        ) {
            return Ok(());
        }
        if kw == "inline-flex" {
            return Err(unsupported!(
                "display",
                raw_value,
                "`display: inline-flex` is outside ZenUI's block/flex/grid box model (inline layout is unsupported)",
                "use `flex w-fit` (`display: flex; width: fit-content;`) for shrink-to-content flex containers",
            ));
        }
        if kw == "inline-grid" {
            return Err(unsupported!(
                "display",
                raw_value,
                "`display: inline-grid` is outside ZenUI's block/flex/grid box model (inline layout is unsupported)",
                "use `grid w-fit` (`display: grid; width: fit-content;`) for shrink-to-content grid containers",
            ));
        }
        if matches!(kw.as_str(), "inline" | "inline-block") {
            return Err(unsupported!(
                "display",
                raw_value,
                "`display: inline*` is outside ZenUI's block/flex/grid box model",
                "use `flex w-fit` for shrink-to-content horizontal flow, or `block` / `flow-root`",
            ));
        }
    }
    if let Some(items) = space_items(value) {
        let kws: Vec<Option<String>> = items.iter().map(as_ident_lower).collect();
        match kws.as_slice() {
            [Some(a), Some(b)]
                if (a == "block"
                    && matches!(b.as_str(), "flow" | "flow-root" | "flex" | "grid"))
                    || (b == "block"
                        && matches!(a.as_str(), "flow" | "flow-root" | "flex" | "grid")) =>
            {
                return Ok(());
            }
            [Some(a), Some(b)] if a == "inline" || b == "inline" => {
                return Err(unsupported!(
                    "display",
                    raw_value,
                    "`display: inline*` is outside ZenUI's block/flex/grid box model",
                    {
                        let inner = if a == "inline" { b } else { a };
                        match inner.as_str() {
                            "flex" => "use `flex w-fit` (`display: flex; width: fit-content;`)",
                            "grid" => "use `grid w-fit` (`display: grid; width: fit-content;`)",
                            _ => "use `flex w-fit`, `block`, or `flow-root`",
                        }
                    },
                ));
            }
            _ => {}
        }
    }
    Err(unsupported!(
        "display",
        raw_value,
        "ZenUI supports `display: block`, `flow`, `flow-root`, `flex`, `grid`, or `none` (inline/table display modes are unsupported)",
        "use `block`, `flow-root`, `flex` (or `flex w-fit` for shrink-to-content), `grid`, or `none`",
    ))
}

fn check_s01_position(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "static" | "relative" | "absolute" | "fixed") {
            return Ok(());
        }
        if kw == "sticky" {
            return Err(unsupported!(
                "position",
                raw_value,
                "`position: sticky` is outside ZenUI's layout positioning model",
                "use `position: relative`, `absolute`, or `fixed` with explicit scroll state",
            ));
        }
    }
    Err(unsupported!(
        "position",
        raw_value,
        "unsupported `position` value",
        "use `static`, `relative`, `absolute`, or `fixed`",
    ))
}

fn check_s01_container_type(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(value, CssValue::Var { .. }) {
        return Ok(());
    }
    if let Some(kw) = as_ident_lower(value)
        && matches!(kw.as_str(), "normal" | "inline-size" | "size")
    {
        return Ok(());
    }
    Err(unsupported!(
        prop_name,
        raw_value,
        "unsupported `container-type` value",
        "use `normal`, `inline-size`, or `size`",
    ))
}

/// 提取合法的 `<custom-ident>`（包含被属性无关值解析器归类为命名色/系统色/currentColor 的标识符，
/// 如 `field`、`canvas`、`mark`、`red`），同时排除 CSS 全局关键字。
pub(super) fn as_custom_ident_lower(v: &CssValue) -> Option<String> {
    super::value::extract_ident_text(v).map(|s| s.to_ascii_lowercase())
}

fn check_s01_container_name(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "container-name",
            raw_value,
            "`container-name` expects `none` or one or more CSS identifiers",
            "use a valid identifier such as `card` or `none`",
        ));
    };
    if items.is_empty() {
        return Err(unsupported!(
            "container-name",
            raw_value,
            "`container-name` expects `none` or one or more CSS identifiers",
            "use a valid identifier such as `card` or `none`",
        ));
    }
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        let Some(ident) = as_custom_ident_lower(item) else {
            return Err(unsupported!(
                "container-name",
                raw_value,
                "`container-name` expects identifiers",
                "use a valid container identifier such as `card`",
            ));
        };
        if ident == "none" && items.len() > 1 {
            return Err(unsupported!(
                "container-name",
                raw_value,
                "`none` cannot be combined with other `container-name` identifiers",
                "use `none` alone or specify custom container identifiers",
            ));
        }
        if matches!(ident.as_str(), "and" | "or" | "not" | "default") {
            return Err(unsupported!(
                "container-name",
                raw_value,
                "reserved query keyword cannot be used as a `container-name`",
                "choose a container name other than `and`, `or`, `not`, or `default`",
            ));
        }
    }
    Ok(())
}

fn check_s01_container_shorthand(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "container",
            raw_value,
            "invalid `container` shorthand",
            "use `container: <name> / inline-size` or `container-type: inline-size`",
        ));
    };
    if let Some(slash) = items.iter().position(|v| matches!(v, CssValue::Delim('/'))) {
        let names = &items[..slash];
        let types = &items[slash + 1..];
        if names.is_empty() || types.len() != 1 {
            return Err(unsupported!(
                "container",
                raw_value,
                "`container` shorthand requires `<name> / <type>`",
                "use `container: card / inline-size`",
            ));
        }
        let name_val = if names.len() == 1 {
            names[0].clone()
        } else {
            CssValue::List {
                separator: ListSeparator::Space,
                items: names.to_vec(),
            }
        };
        check_s01_container_name(&name_val, raw_value)?;
        return check_s01_container_type("container", &types[0], raw_value);
    }
    // CSS Containment Level 3：`container: <name>` 省略 `/ <type>` 时等价于 `container-type: normal`。
    check_s01_container_name(value, raw_value)
}

fn check_s01_text_decoration(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(
            kw.as_str(),
            "none" | "underline" | "overline" | "line-through"
        ) {
            return Ok(());
        }
        if matches!(kw.as_str(), "blink" | "spelling-error" | "grammar-error") {
            return Err(unsupported!(
                prop_name,
                raw_value,
                "`blink`, `spelling-error`, and `grammar-error` text decorations are outside ZenUI's paint model",
                "use `none`, `underline`, `overline`, or `line-through`",
            ));
        }
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "unsupported `text-decoration` value",
            "use `none`, `underline`, `overline`, `line-through`, and optional style/color/thickness",
        ));
    };
    if prop_name == "text-decoration-line" {
        if items.len() > 1 {
            let mut seen = [false; 3];
            let valid_lines = items.iter().all(|it| {
                if matches!(it, CssValue::Var { .. }) {
                    return true;
                }
                let idx = match as_ident_lower(it).as_deref() {
                    Some("underline") => 0,
                    Some("overline") => 1,
                    Some("line-through") => 2,
                    _ => return false,
                };
                let dup = seen[idx];
                seen[idx] = true;
                !dup
            });
            if valid_lines {
                return Ok(());
            }
        }
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid `text-decoration-line` value",
            "use `none` or a combination of `underline`, `overline`, and `line-through`",
        ));
    }

    // `text-decoration` 简写按槽位唯一性与 line 连续性校验：
    // CSS Text Decoration 要求 `<'text-decoration-line'>` 关键字必须构成连续片段，不可被 style/color/thickness 拆散。
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LineRun {
        NotStarted,
        Active,
        Ended,
    }
    let mut seen_lines = [false; 3];
    let mut line_run = LineRun::NotStarted;
    let mut saw_none = false;
    let mut saw_style = false;
    let mut saw_color = false;
    let mut saw_thickness = false;
    for it in items {
        if matches!(it, CssValue::Var { .. }) {
            continue;
        }
        if let Some(kw) = as_ident_lower(it) {
            match kw.as_str() {
                "blink" | "spelling-error" | "grammar-error" => {
                    return Err(unsupported!(
                        prop_name,
                        raw_value,
                        "`blink`, `spelling-error`, and `grammar-error` text decorations are outside ZenUI's paint model",
                        "use `none`, `underline`, `overline`, or `line-through`",
                    ));
                }
                "none" => {
                    if saw_none || seen_lines.iter().any(|&b| b) {
                        return Err(unsupported!(
                            prop_name,
                            raw_value,
                            "`none` cannot combine with other line keywords in `text-decoration`",
                            "use `none` alone or combine `underline`, `overline`, `line-through`",
                        ));
                    }
                    saw_none = true;
                    continue;
                }
                "underline" | "overline" | "line-through" => {
                    if line_run == LineRun::Ended {
                        return Err(unsupported!(
                            prop_name,
                            raw_value,
                            "`text-decoration` line keywords must form a single contiguous run",
                            "place line keywords adjacent to each other without splitting them by style, color, or thickness",
                        ));
                    }
                    let idx = match kw.as_str() {
                        "underline" => 0,
                        "overline" => 1,
                        "line-through" => 2,
                        _ => unreachable!(),
                    };
                    if saw_none || seen_lines[idx] {
                        return Err(unsupported!(
                            prop_name,
                            raw_value,
                            "duplicate or conflicting line keyword in `text-decoration`",
                            "use `none`, `underline`, `overline`, or `line-through`",
                        ));
                    }
                    seen_lines[idx] = true;
                    line_run = LineRun::Active;
                    continue;
                }
                "solid" | "double" | "dotted" | "dashed" | "wavy" => {
                    if saw_style {
                        return Err(unsupported!(
                            prop_name,
                            raw_value,
                            "duplicate style keyword in `text-decoration`",
                            "specify at most one decoration style",
                        ));
                    }
                    if line_run == LineRun::Active {
                        line_run = LineRun::Ended;
                    }
                    saw_style = true;
                    continue;
                }
                "auto" | "from-font" => {
                    if saw_thickness {
                        return Err(unsupported!(
                            prop_name,
                            raw_value,
                            "duplicate thickness component in `text-decoration`",
                            "specify at most one decoration thickness",
                        ));
                    }
                    if line_run == LineRun::Active {
                        line_run = LineRun::Ended;
                    }
                    saw_thickness = true;
                    continue;
                }
                _ => {}
            }
        }
        if !saw_color && is_color_value(it) {
            if line_run == LineRun::Active {
                line_run = LineRun::Ended;
            }
            saw_color = true;
            continue;
        }
        if !saw_thickness && is_non_negative_length_percentage(it) {
            if line_run == LineRun::Active {
                line_run = LineRun::Ended;
            }
            saw_thickness = true;
            continue;
        }
        return Err(unsupported!(
            prop_name,
            raw_value,
            "unsupported `text-decoration` value",
            "use `none`, `underline`, `overline`, `line-through`, and optional style/color/thickness",
        ));
    }
    Ok(())
}

fn check_s01_overflow(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "invalid `overflow` value",
            "use `visible`, `hidden`, `scroll`, or `auto`",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported!(
            prop_name,
            raw_value,
            "unexpected number of `overflow` keywords",
            "use 1 or 2 values from `visible`, `hidden`, `scroll`, `auto`",
        ));
    }
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        match as_ident_lower(item).as_deref() {
            Some("visible" | "hidden" | "clip" | "scroll" | "auto") => {}
            _ => {
                return Err(unsupported!(
                    prop_name,
                    raw_value,
                    "unsupported `overflow` value",
                    "use `visible`, `hidden`, `clip`, `scroll`, or `auto`",
                ));
            }
        }
    }
    Ok(())
}

fn check_s01_grid_auto_flow(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "grid-auto-flow",
            raw_value,
            "invalid `grid-auto-flow` value",
            "use `row`, `column`, `dense`, `row dense`, or `column dense`",
        ));
    };
    let kws: Vec<Option<String>> = items.iter().map(as_ident_lower).collect();
    let ok = match kws.as_slice() {
        [Some(a)] => matches!(a.as_str(), "row" | "column" | "dense"),
        [Some(a), Some(b)] => {
            (matches!(a.as_str(), "row" | "column") && b == "dense")
                || (a == "dense" && matches!(b.as_str(), "row" | "column"))
        }
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(unsupported!(
            "grid-auto-flow",
            raw_value,
            "invalid `grid-auto-flow` value",
            "use `row`, `column`, `dense`, `row dense`, or `column dense`",
        ))
    }
}

fn check_s01_object_position(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "object-position",
            raw_value,
            "invalid `object-position` value",
            "use 1 or 2 alignment keywords (`left`, `right`, `top`, `bottom`, `center`)",
        ));
    };
    if items.is_empty() || items.len() > 2 {
        return Err(unsupported!(
            "object-position",
            raw_value,
            "`object-position` supports 1 or 2 alignment keywords in S01",
            "use `center`, `top`, `bottom`, `left`, `right`, or a valid horizontal+vertical pair",
        ));
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Axis {
        Horiz,
        Vert,
        Center,
        Dynamic,
    }
    let classify = |v: &CssValue| -> Option<Axis> {
        if matches!(v, CssValue::Var { .. }) {
            return Some(Axis::Dynamic);
        }
        match as_ident_lower(v).as_deref() {
            Some("left" | "right") => Some(Axis::Horiz),
            Some("top" | "bottom") => Some(Axis::Vert),
            Some("center") => Some(Axis::Center),
            _ => None,
        }
    };
    match items {
        [a] if classify(a).is_some() => Ok(()),
        [a, b] => match (classify(a), classify(b)) {
            (Some(Axis::Horiz), Some(Axis::Horiz)) | (Some(Axis::Vert), Some(Axis::Vert)) => {
                Err(unsupported!(
                    "object-position",
                    raw_value,
                    "`object-position` cannot pair two keywords on the same axis",
                    "pair one horizontal keyword (`left`/`right`) with one vertical keyword (`top`/`bottom`) or `center`",
                ))
            }
            (Some(_), Some(_)) => Ok(()),
            _ => Err(unsupported!(
                "object-position",
                raw_value,
                "unsupported `object-position` component in S01",
                "use `left`, `right`, `top`, `bottom`, or `center`",
            )),
        },
        _ => Err(unsupported!(
            "object-position",
            raw_value,
            "unsupported `object-position` component in S01",
            "use `left`, `right`, `top`, `bottom`, or `center`",
        )),
    }
}
