//! S01 能力矩阵的属性值级与简写分量校验。
//!
//! 本模块对 [`super::capability::CapabilityMatrix::CURRENT`] 放行的全部 S01 标准属性执行
//! 闭默认（fail-closed）值文法校验，确保不会有 S01 渲染器无法表达的简写分量、多值列表、
//! 枚举外关键字或类型错误值绕过解析期门禁。

use zenui_css::value::{CssValue, CssWideKeyword, ListSeparator};

use super::capability::{CapabilityError, CapabilityStatus};
pub(super) use super::capability_calc::{
    TimingStatus, as_ident_lower, classify_timing_function,
    function_first_arg_numbers_are_integers, is_angle_value, is_border_width_token, is_color_value,
    is_finite_number, is_integer_value, is_length_percentage, is_length_unit, is_length_value,
    is_non_negative_length_percentage, is_non_negative_length_value, is_number_or_percentage,
    is_time_unit, space_items, top_level_numbers_are_integers,
};
use super::capability_calc::{eval_const_number, is_finite_calc_number};
use super::capability_motion::{
    check_s01_animation, check_s01_transition_duration, check_s01_transition_property,
    check_s01_transition_shorthand, check_s01_transition_timing,
};
use super::capability_paint::{
    check_s01_background, check_s01_border_color, check_s01_border_radius,
    check_s01_border_width_list, check_s01_box_shadow, check_s01_grid_placement,
    check_s01_grid_tracks, check_s01_rotate, check_s01_scale, check_s01_stroke_shorthand,
    check_s01_stroke_style_only, check_s01_transform, check_s01_translate,
};
use super::property::StandardProperty;

pub(super) fn unsupported(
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

pub(super) fn deferred(
    prop_name: &str,
    raw_value: &str,
    step: &'static str,
    reason: &'static str,
    suggestion: Option<&'static str>,
) -> CapabilityError {
    CapabilityError::new(
        format!("{prop_name}: {raw_value}"),
        CapabilityStatus::Deferred {
            step,
            reason,
            suggestion,
        },
    )
}

fn check_keyword_allowlist(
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
    Err(unsupported(prop_name, raw_value, reason, suggestion))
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
        return Err(unsupported(
            prop_name,
            raw_value,
            "expected a valid CSS length value",
            "provide 1 to 4 space-separated lengths or percentages",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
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
            return Err(unsupported(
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

/// 对全部 S01 `Supported` 标准属性执行闭默认（fail-closed）值级与简写分量准入检查。
pub(super) fn check_property_value(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let prop_name = prop.css_name();
    // `animation` 对 `var(...)` 只放行 `--animate-spin` 与 `--animate-pulse`，因此先处理。
    if matches!(prop, StandardProperty::Animation) {
        return check_s01_animation(value, raw_value);
    }
    // 若 CSS 初始值本身被门禁排除（`Unsupported` 或 `Deferred`），在解析期阻断静态必落入初始值的
    // CSS-wide 关键字（`initial`，以及非继承属性 `display`/`transition*` 上的 `unset`/`revert`）；
    // 上下文相关的 `revert-layer`、`inherit` 与继承属性 `cursor` 的 `unset`/`revert` 在 resolve 期落定后复核。
    if let CssValue::Wide(kw) = value {
        let resets_to_initial = matches!(
            kw,
            CssWideKeyword::Initial | CssWideKeyword::Unset | CssWideKeyword::Revert
        );
        match prop {
            StandardProperty::Display if resets_to_initial => {
                return Err(unsupported(
                    prop_name,
                    raw_value,
                    "CSS initial `display` is `inline`, which is unsupported in ZenUI; `initial`, `unset`, and `revert` cannot bypass the display gate",
                    "use `display: block`, `flow-root`, `flex` (or `flex w-fit`), `grid`, `none`, or `revert-layer`",
                ));
            }
            StandardProperty::Cursor if *kw == CssWideKeyword::Initial => {
                return Err(unsupported(
                    prop_name,
                    raw_value,
                    "CSS initial `cursor` is `auto`, which is outside ZenUI's closed `Cursor` vocabulary",
                    "use `default`, `text`, `pointer`, `grab`, `grabbing`, `col-resize`, `row-resize`, `not-allowed`, or `inherit`",
                ));
            }
            StandardProperty::TransitionProperty | StandardProperty::Transition
                if resets_to_initial =>
            {
                return Err(deferred(
                    prop_name,
                    raw_value,
                    "S06",
                    "resetting `transition-property` to CSS initial `all` lands in step S06",
                    Some(
                        "use `transition-property: none`, explicit supported paint properties, `revert-layer`, or `inherit`",
                    ),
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
        P::Direction => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["ltr", "rtl"],
            "`direction` only accepts `ltr` or `rtl`",
            "use `ltr` or `rtl`",
        ),
        P::BoxSizing => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["border-box", "content-box"],
            "`box-sizing` only accepts `border-box` or `content-box`",
            "use `border-box` or `content-box`",
        ),
        P::Visibility => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["visible", "hidden", "collapse"],
            "`visibility` only accepts `visible`, `hidden`, or `collapse`",
            "use `visible`, `hidden`, or `collapse`",
        ),
        P::Float => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["none", "left", "right", "inline-start", "inline-end"],
            "unsupported `float` value",
            "use `none`, `left`, `right`, `inline-start`, or `inline-end`",
        ),
        P::Clear => check_keyword_allowlist(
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
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "`order` expects a CSS integer",
                    "use an integer such as `-1`, `0`, or `2`",
                ))
            }
        }
        P::FontFamily => check_s02_font_family(value, raw_value),
        P::ColorScheme => check_s02_color_scheme(value, raw_value),
        P::ScrollbarWidth => check_keyword_allowlist(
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
        P::Cursor => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &[
                "default",
                "text",
                "pointer",
                "grab",
                "grabbing",
                "col-resize",
                "row-resize",
                "not-allowed",
            ],
            "cursor value is outside ZenUI's closed S01 `Cursor` vocabulary",
            "use `default`, `text`, `pointer`, `grab`, `grabbing`, `col-resize`, `row-resize`, or `not-allowed`",
        ),
        P::TextAlign => {
            if as_ident_lower(value).as_deref() == Some("justify") {
                return Err(deferred(
                    prop_name,
                    raw_value,
                    "S08",
                    "`text-align: justify` lands with typographic justification in step S08",
                    Some("use `start`, `end`, `left`, `right`, or `center` in S01"),
                ));
            }
            check_keyword_allowlist(
                prop_name,
                value,
                raw_value,
                &["start", "end", "left", "right", "center"],
                "unsupported `text-align` value in S01",
                "use `start`, `end`, `left`, `right`, or `center`",
            )
        }
        P::TextWrap | P::TextWrapMode => check_s01_text_wrap(prop_name, value, raw_value),
        P::TextOverflow => {
            if matches!(value, CssValue::String(_)) {
                return Err(deferred(
                    prop_name,
                    raw_value,
                    "S03",
                    "custom `text-overflow` string rendering lands in step S03",
                    Some("use `clip` or `ellipsis` in S01"),
                ));
            }
            check_keyword_allowlist(
                prop_name,
                value,
                raw_value,
                &["clip", "ellipsis"],
                "`text-overflow` only accepts `clip`, `ellipsis`, or a string",
                "use `clip` or `ellipsis`",
            )
        }
        P::WhiteSpace => check_s01_white_space(value, raw_value),
        P::WordBreak => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["normal", "break-all", "keep-all"],
            "unsupported `word-break` value in S01",
            "use `normal`, `break-all`, or `keep-all`",
        ),
        P::OverflowWrap => check_keyword_allowlist(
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
        P::FlexDirection => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["row", "row-reverse", "column", "column-reverse"],
            "invalid `flex-direction` value",
            "use `row`, `row-reverse`, `column`, or `column-reverse`",
        ),
        P::FlexWrap => check_keyword_allowlist(
            prop_name,
            value,
            raw_value,
            &["nowrap", "wrap", "wrap-reverse"],
            "invalid `flex-wrap` value",
            "use `nowrap`, `wrap`, or `wrap-reverse`",
        ),
        P::AlignContent => check_keyword_allowlist(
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
        P::AlignItems => check_keyword_allowlist(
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
        P::JustifyContent => check_keyword_allowlist(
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
        P::JustifyItems => check_keyword_allowlist(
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
        P::AlignSelf => check_keyword_allowlist(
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
        P::JustifySelf => check_keyword_allowlist(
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
        P::PlaceItems => check_s02_place_shorthand(
            prop_name,
            value,
            raw_value,
            P::AlignItems,
            P::JustifyItems,
        ),
        P::PlaceSelf => check_s02_place_shorthand(
            prop_name,
            value,
            raw_value,
            P::AlignSelf,
            P::JustifySelf,
        ),
        P::GridAutoFlow => check_s01_grid_auto_flow(value, raw_value),
        P::ObjectFit => check_keyword_allowlist(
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
                Err(unsupported(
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
                Err(unsupported(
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
        P::FontSize => check_length_list(prop_name, value, raw_value, 1, false, true, true),
        P::LineHeight => check_s01_line_height(value, raw_value),
        P::FontWeight => check_s01_font_weight(value, raw_value),
        P::LetterSpacing => {
            if as_ident_lower(value).as_deref() == Some("normal") || is_length_value(value) {
                Ok(())
            } else {
                Err(unsupported(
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
                Err(unsupported(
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
                Err(unsupported(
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
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "expected a single CSS color value",
                    "use a hex/named/oklch/rgb/hsl/`color-mix()` color, `currentColor`, or `var(--...)`",
                ))
            }
        }
        P::BorderColor => check_s01_border_color(value, raw_value),
        P::BorderRadius => check_s01_border_radius(value, raw_value),
        P::BorderStyle | P::OutlineStyle => {
            check_s01_stroke_style_only(prop_name, value, raw_value)
        }
        P::Border | P::Outline => check_s01_stroke_shorthand(prop_name, value, raw_value),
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
                Err(unsupported(
                    prop_name,
                    raw_value,
                    "`stroke-width` expects a non-negative number, length, or percentage",
                    "use a non-negative numeric or length stroke width such as `2` or `1.5px`",
                ))
            }
        }
        P::Background => check_s01_background(value, raw_value),
        P::BoxShadow => check_s01_box_shadow(value, raw_value),
        P::Transform => check_s01_transform(value, raw_value),
        P::Translate => check_s01_translate(value, raw_value),
        P::Scale => check_s01_scale(value, raw_value),
        P::Rotate => check_s01_rotate(value, raw_value),
        P::TransitionProperty => check_s01_transition_property(value, raw_value),
        P::TransitionDuration => check_s01_transition_duration(value, raw_value),
        P::TransitionTimingFunction => check_s01_transition_timing(value, raw_value),
        P::Transition => check_s01_transition_shorthand(value, raw_value),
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
        _ => Err(unsupported(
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
        return Err(unsupported(
            "flex-flow",
            raw_value,
            "invalid `flex-flow` value",
            "use `<flex-direction>` and/or `<flex-wrap>` (e.g. `column wrap`)",
        ));
    };
    if items.is_empty() || items.len() > 2 {
        return Err(unsupported(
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
                return Err(unsupported(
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
        if matches!(kw.as_str(), "block" | "flow" | "flow-root" | "flex" | "grid" | "none") {
            return Ok(());
        }
        if kw == "-webkit-box" {
            return Err(deferred(
                "display",
                raw_value,
                "S03",
                "`display: -webkit-box` line clamping (`line-clamp-*`) lands with extended typography in step S03",
                Some("use `truncate` or `display: flex` until S03"),
            ));
        }
        if kw == "inline-flex" {
            return Err(unsupported(
                "display",
                raw_value,
                "`display: inline-flex` is outside ZenUI's block/flex/grid box model (inline layout is unsupported)",
                "use `flex w-fit` (`display: flex; width: fit-content;`) for shrink-to-content flex containers",
            ));
        }
        if kw == "inline-grid" {
            return Err(unsupported(
                "display",
                raw_value,
                "`display: inline-grid` is outside ZenUI's block/flex/grid box model (inline layout is unsupported)",
                "use `grid w-fit` (`display: grid; width: fit-content;`) for shrink-to-content grid containers",
            ));
        }
        if matches!(kw.as_str(), "inline" | "inline-block") {
            return Err(unsupported(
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
                if (a == "block" && matches!(b.as_str(), "flow" | "flow-root" | "flex" | "grid"))
                    || (b == "block"
                        && matches!(a.as_str(), "flow" | "flow-root" | "flex" | "grid")) =>
            {
                return Ok(());
            }
            [Some(a), Some(b)] if a == "inline" || b == "inline" => {
                let inner = if a == "inline" { b } else { a };
                let suggestion = match inner.as_str() {
                    "flex" => "use `flex w-fit` (`display: flex; width: fit-content;`)",
                    "grid" => "use `grid w-fit` (`display: grid; width: fit-content;`)",
                    _ => "use `flex w-fit`, `block`, or `flow-root`",
                };
                return Err(unsupported(
                    "display",
                    raw_value,
                    "`display: inline*` is outside ZenUI's block/flex/grid box model",
                    suggestion,
                ));
            }
            _ => {}
        }
    }
    Err(unsupported(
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
            return Err(unsupported(
                "position",
                raw_value,
                "`position: sticky` is outside ZenUI's layout positioning model",
                "use `position: relative`, `absolute`, or `fixed` with explicit scroll state",
            ));
        }
    }
    Err(unsupported(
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
    Err(unsupported(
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
        return Err(unsupported(
            "container-name",
            raw_value,
            "`container-name` expects `none` or one or more CSS identifiers",
            "use a valid identifier such as `card` or `none`",
        ));
    };
    if items.is_empty() {
        return Err(unsupported(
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
            return Err(unsupported(
                "container-name",
                raw_value,
                "`container-name` expects identifiers",
                "use a valid container identifier such as `card`",
            ));
        };
        if ident == "none" && items.len() > 1 {
            return Err(unsupported(
                "container-name",
                raw_value,
                "`none` cannot be combined with other `container-name` identifiers",
                "use `none` alone or specify custom container identifiers",
            ));
        }
        if matches!(ident.as_str(), "and" | "or" | "not" | "default") {
            return Err(unsupported(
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
        return Err(unsupported(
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
            return Err(unsupported(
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

fn check_s01_text_wrap(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let is_mode_only = prop_name == "text-wrap-mode";
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "wrap" | "nowrap") || (!is_mode_only && kw == "auto") {
            return Ok(());
        }
        if !is_mode_only && matches!(kw.as_str(), "balance" | "pretty" | "stable") {
            return Err(deferred(
                prop_name,
                raw_value,
                "S08",
                "typographic line wrapping styles (`balance`/`pretty`/`stable`) land in step S08",
                Some("use `text-wrap: wrap`, `nowrap`, or `auto` until S08"),
            ));
        }
    }
    if !is_mode_only
        && let Some(items) = space_items(value)
        && items.len() == 2
    {
        let k0 = as_ident_lower(&items[0]);
        let k1 = as_ident_lower(&items[1]);
        let is_mode = |k: Option<&str>| matches!(k, Some("wrap" | "nowrap"));
        let is_deferred_style =
            |k: Option<&str>| matches!(k, Some("balance" | "pretty" | "stable"));
        if (is_mode(k0.as_deref()) && k1.as_deref() == Some("auto"))
            || (k0.as_deref() == Some("auto") && is_mode(k1.as_deref()))
        {
            return Ok(());
        }
        if (is_mode(k0.as_deref()) && is_deferred_style(k1.as_deref()))
            || (is_deferred_style(k0.as_deref()) && is_mode(k1.as_deref()))
        {
            return Err(deferred(
                prop_name,
                raw_value,
                "S08",
                "typographic line wrapping styles (`balance`/`pretty`/`stable`) land in step S08",
                Some("use `text-wrap: wrap`, `nowrap`, or `auto` until S08"),
            ));
        }
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "unsupported `text-wrap` value in S01",
        "use `wrap`, `nowrap`, or `auto`",
    ))
}

fn check_s01_text_decoration(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "none" | "underline" | "line-through") {
            return Ok(());
        }
        if matches!(
            kw.as_str(),
            "overline" | "blink" | "spelling-error" | "grammar-error"
        ) {
            return Err(deferred(
                prop_name,
                raw_value,
                "S03",
                "`overline`, `blink`, `spelling-error`, and `grammar-error` text decorations land in step S03 (S01 supports `none`, `underline`, and `line-through`)",
                Some("use `underline`, `line-through`, or `none` in S01"),
            ));
        }
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unsupported `text-decoration` value in S01",
            "use `none`, `underline`, or `line-through`",
        ));
    };
    if prop_name == "text-decoration-line" {
        if items.len() > 1 {
            let mut seen = [false; 4];
            let valid_lines = items.iter().all(|it| {
                if matches!(it, CssValue::Var { .. }) {
                    return true;
                }
                let idx = match as_ident_lower(it).as_deref() {
                    Some("underline") => 0,
                    Some("overline") => 1,
                    Some("line-through") => 2,
                    Some("blink") => 3,
                    _ => return false,
                };
                let dup = seen[idx];
                seen[idx] = true;
                !dup
            });
            if valid_lines {
                return Err(deferred(
                    prop_name,
                    raw_value,
                    "S03",
                    "multi-line `text-decoration-line` combinations land in step S03 (S01 supports single `none`, `underline`, or `line-through`)",
                    Some("use a single `underline`, `line-through`, or `none` value in S01"),
                ));
            }
        }
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `text-decoration-line` value",
            "use `none`, `underline`, or `line-through`",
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
    let mut seen_lines = [false; 4];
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
                "none" | "spelling-error" | "grammar-error" => {
                    if saw_none || seen_lines.iter().any(|&b| b) {
                        return Err(unsupported(
                            prop_name,
                            raw_value,
                            "`none`, `spelling-error`, and `grammar-error` cannot combine with other line keywords in `text-decoration`",
                            "use `none`, `underline`, or `line-through`",
                        ));
                    }
                    saw_none = true;
                    continue;
                }
                "underline" | "overline" | "line-through" | "blink" => {
                    if line_run == LineRun::Ended {
                        return Err(unsupported(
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
                        "blink" => 3,
                        _ => unreachable!(),
                    };
                    if saw_none || seen_lines[idx] {
                        return Err(unsupported(
                            prop_name,
                            raw_value,
                            "duplicate or conflicting line keyword in `text-decoration`",
                            "use `none`, `underline`, or `line-through`",
                        ));
                    }
                    seen_lines[idx] = true;
                    line_run = LineRun::Active;
                    continue;
                }
                "solid" | "double" | "dotted" | "dashed" | "wavy" => {
                    if saw_style {
                        return Err(unsupported(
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
                        return Err(unsupported(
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
        return Err(unsupported(
            prop_name,
            raw_value,
            "unsupported `text-decoration` value in S01",
            "use `none`, `underline`, or `line-through`",
        ));
    }
    Err(deferred(
        prop_name,
        raw_value,
        "S03",
        "multi-line and styled/colored/thick `text-decoration` shorthands land in step S03 (S01 supports single `none`, `underline`, or `line-through`)",
        Some("use a single `underline`, `line-through`, or `none` value in S01"),
    ))
}

fn check_s01_overflow(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `overflow` value",
            "use `visible`, `hidden`, `scroll`, or `auto`",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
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
                return Err(unsupported(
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
        return Err(unsupported(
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
        Err(unsupported(
            "grid-auto-flow",
            raw_value,
            "invalid `grid-auto-flow` value",
            "use `row`, `column`, `dense`, `row dense`, or `column dense`",
        ))
    }
}

fn check_s01_white_space(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "normal" | "nowrap") {
            return Ok(());
        }
        if matches!(
            kw.as_str(),
            "pre" | "pre-line" | "pre-wrap" | "break-spaces"
        ) {
            return Err(deferred(
                "white-space",
                raw_value,
                "S03",
                "whitespace-preserving modes (`pre`, `pre-line`, `pre-wrap`, `break-spaces`) land in step S03 (S01 supports `normal` and `nowrap`)",
                Some("use `white-space: normal` or `white-space: nowrap` in S01"),
            ));
        }
    }
    Err(unsupported(
        "white-space",
        raw_value,
        "unsupported `white-space` value in S01",
        "use `normal` or `nowrap`",
    ))
}

fn check_s01_object_position(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "object-position",
            raw_value,
            "invalid `object-position` value",
            "use 1 or 2 alignment keywords (`left`, `right`, `top`, `bottom`, `center`)",
        ));
    };
    if items.is_empty() || items.len() > 2 {
        return Err(unsupported(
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
                Err(unsupported(
                    "object-position",
                    raw_value,
                    "`object-position` cannot pair two keywords on the same axis",
                    "pair one horizontal keyword (`left`/`right`) with one vertical keyword (`top`/`bottom`) or `center`",
                ))
            }
            (Some(_), Some(_)) => Ok(()),
            _ => Err(unsupported(
                "object-position",
                raw_value,
                "unsupported `object-position` component in S01",
                "use `left`, `right`, `top`, `bottom`, or `center`",
            )),
        },
        _ => Err(unsupported(
            "object-position",
            raw_value,
            "unsupported `object-position` component in S01",
            "use `left`, `right`, `top`, `bottom`, or `center`",
        )),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SizeKind {
    Primary,
    Min,
    Max,
    FlexBasis,
}

fn check_s01_size(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    kind: SizeKind,
) -> Result<(), CapabilityError> {
    let allow_none = kind == SizeKind::Max;
    let allow_content = kind == SizeKind::FlexBasis;
    let allow_intrinsic = matches!(kind, SizeKind::Primary | SizeKind::FlexBasis);
    if let Some(kw) = as_ident_lower(value) {
        if kw == "auto" && !allow_none {
            return Ok(());
        }
        if kw == "none" && allow_none {
            return Ok(());
        }
        if kw == "content" && allow_content {
            return Ok(());
        }
        if matches!(
            kw.as_str(),
            "min-content" | "max-content" | "fit-content" | "stretch"
        ) {
            if allow_intrinsic {
                return Ok(());
            }
            return Err(unsupported(
                prop_name,
                raw_value,
                "intrinsic sizing keywords (`min-content`, `max-content`, `fit-content`, `stretch`) are not supported on `min-*`/`max-*` limits by the Taffy 0.15 layout model",
                "use an explicit length, percentage, `calc(...)`, or `auto`/`none` on `min-*`/`max-*`, and apply intrinsic sizing keywords on `width`/`height`/`inline-size`/`block-size`/`flex-basis`",
            ));
        }
    }
    if is_non_negative_length_percentage(value) {
        return Ok(());
    }
    if super::calc_size::is_valid_calc_size_for_prop(value, !allow_none, allow_content, !allow_content)
    {
        return Err(unsupported(
            prop_name,
            raw_value,
            "`calc-size()` intrinsic sizing calculation is outside ZenUI's desktop layout model",
            "use an explicit length, percentage, `calc(...)`, `min-content`, `max-content`, `fit-content`, `stretch`, or `auto`/`none`",
        ));
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "invalid CSS sizing value",
        "use a CSS length, percentage, `calc(...)`, `var(--...)`, or a supported sizing keyword",
    ))
}

fn check_s01_flex(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if matches!(
        as_ident_lower(value).as_deref(),
        Some("none" | "auto")
    ) {
        return Ok(());
    }
    if matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
        || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
    {
        return Ok(());
    }
    if let Some(items) = space_items(value) {
        let is_non_neg_num = |v: &CssValue| {
            matches!(v, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(v, CssValue::Calc(e) if is_finite_calc_number(e))
                || matches!(v, CssValue::Var { .. })
        };
        let is_basis = |v: &CssValue| {
            is_non_negative_length_percentage(v)
                || matches!(
                    as_ident_lower(v).as_deref(),
                    Some(
                        "auto"
                            | "content"
                            | "min-content"
                            | "max-content"
                            | "fit-content"
                            | "stretch"
                    )
                )
        };
        // CSS Flexbox 1：前置 `<flex-basis>` 不允许无单位数字（如 `flex: 0 1 1` 非法）；
        // 纯数值 `calc()`（如 `flex: calc(0) 1 1`）已由 `is_basis` 拒绝，同时放行动态 `flex: calc(var(--x)) 1 1`。
        let is_leading_basis = |v: &CssValue| !matches!(v, CssValue::Number(_)) && is_basis(v);
        let is_valid_multi_flex = match items {
            [a] => is_leading_basis(a),
            [a, b] => {
                (is_non_neg_num(a) && (is_non_neg_num(b) || is_basis(b)))
                    || (is_leading_basis(a) && is_non_neg_num(b))
            }
            [a, b, c] => {
                (is_non_neg_num(a) && is_non_neg_num(b) && is_basis(c))
                    || (is_leading_basis(a) && is_non_neg_num(b) && is_non_neg_num(c))
            }
            _ => false,
        };
        if is_valid_multi_flex {
            return Ok(());
        }
    }
    Err(unsupported(
        "flex",
        raw_value,
        "invalid `flex` shorthand value",
        "use `none`, `auto`, a non-negative grow factor, or `<flex-grow> [<flex-shrink>] [<flex-basis>]`",
    ))
}

fn check_s01_aspect_ratio(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let is_positive_num = |v: &CssValue| {
        matches!(v, CssValue::Number(n) if n.is_finite() && *n > 0.0)
            || matches!(
                v,
                CssValue::Calc(e)
                    if is_finite_calc_number(e) && eval_const_number(e).is_none_or(|n| n > 0.0)
            )
            || matches!(v, CssValue::Var { .. })
    };
    let is_ratio_slice = |slice: &[CssValue]| match slice {
        [
            CssValue::Ratio {
                numerator,
                denominator,
            },
        ] => numerator.is_finite() && denominator.is_finite() && *numerator > 0.0 && *denominator > 0.0,
        [single] => is_positive_num(single),
        [num, CssValue::Delim('/'), den] => is_positive_num(num) && is_positive_num(den),
        _ => false,
    };
    if as_ident_lower(value).as_deref() == Some("auto")
        || matches!(
            value,
            CssValue::Ratio {
                numerator,
                denominator
            } if numerator.is_finite() && denominator.is_finite() && *numerator > 0.0 && *denominator > 0.0
        )
        || space_items(value).is_some_and(is_ratio_slice)
    {
        return Ok(());
    }
    if let Some(items) = space_items(value) {
        let is_auto_and_ratio = match items {
            [first, rest @ ..] if as_ident_lower(first).as_deref() == Some("auto") => {
                is_ratio_slice(rest)
            }
            [rest @ .., last] if as_ident_lower(last).as_deref() == Some("auto") => {
                is_ratio_slice(rest)
            }
            _ => false,
        };
        if is_auto_and_ratio {
            return Ok(());
        }
    }
    Err(unsupported(
        "aspect-ratio",
        raw_value,
        "`aspect-ratio` expects `auto`, a positive ratio, or `auto <ratio>`",
        "use `auto`, `1 / 1`, `16 / 9`, or `auto 16 / 9`",
    ))
}

fn check_s02_place_shorthand(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    first_prop: StandardProperty,
    second_prop: StandardProperty,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `place-*` shorthand value",
            "provide 1 or 2 alignment keywords",
        ));
    };
    match items {
        [only] => {
            if !matches!(only, CssValue::Var { .. }) {
                check_property_value(first_prop, only, raw_value)?;
                check_property_value(second_prop, only, raw_value)?;
            }
            Ok(())
        }
        [first, second] => {
            if !matches!(first, CssValue::Var { .. }) {
                check_property_value(first_prop, first, raw_value)?;
            }
            if !matches!(second, CssValue::Var { .. }) {
                check_property_value(second_prop, second, raw_value)?;
            }
            Ok(())
        }
        _ => Err(unsupported(
            prop_name,
            raw_value,
            "`place-*` expects 1 or 2 alignment keywords",
            "provide 1 or 2 supported alignment keywords (e.g. `center`, `start end`)",
        )),
    }
}

fn check_s02_font_family(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    let entries: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => {
            return Err(unsupported(
                "font-family",
                raw_value,
                "empty `font-family` list",
                "specify one or more registered or generic font family names",
            ));
        }
        other => std::slice::from_ref(other),
    };
    if !entries.is_empty()
        && entries.iter().all(|entry| {
            super::value::css_value_contains_var(entry)
                || super::shorthand_bg_font::is_valid_single_family_entry(entry)
        })
    {
        Ok(())
    } else {
        Err(unsupported(
            "font-family",
            raw_value,
            "invalid `font-family` syntax",
            "use comma-separated font family names or generic families (e.g. `\"Inter\", sans-serif`)",
        ))
    }
}

fn check_s02_color_scheme(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    if super::decl_validate_fn::eval_color_scheme(value).is_some() {
        Ok(())
    } else {
        Err(unsupported(
            "color-scheme",
            raw_value,
            "invalid `color-scheme` value",
            "use `normal`, `light`, `dark`, `light dark`, `only light`, or `only dark`",
        ))
    }
}

fn check_s02_grid_template_areas(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    if super::shorthand_grid_flex::parse_and_format_grid_template_areas(value).is_some() {
        Ok(())
    } else {
        Err(unsupported(
            "grid-template-areas",
            raw_value,
            "invalid `grid-template-areas` value (rows must have equal column counts and named areas must be rectangular)",
            "use `none` or equal-width quoted row strings such as `\"a a\" \"b c\"`",
        ))
    }
}

fn check_s02_grid_template_or_grid(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
    is_grid: bool,
) -> Result<(), CapabilityError> {
    let prop_name = prop.css_name();
    if !function_first_arg_numbers_are_integers(raw_value, "repeat") {
        return Err(unsupported(
            prop_name,
            raw_value,
            "`repeat()` track count must be a CSS `<integer>` token",
            "use a positive integer such as `repeat(2, 1fr)`",
        ));
    }
    if super::value::css_value_contains_var(value) {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid shorthand syntax",
            "use `none`, `<rows> / <columns>`, or area template syntax",
        ));
    };
    let expanded = if is_grid {
        super::shorthand_grid_flex::expand_grid_shorthand(items)
    } else {
        super::shorthand_grid_flex::expand_grid_template(items)
    };
    let Some(decls) = expanded else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid shorthand syntax",
            "use `none`, `<rows> / <columns>`, area template strings, or `auto-flow` syntax",
        ));
    };
    for (target, sub_val) in decls {
        let sub_raw = super::shorthand::serialize_css_value_raw(&sub_val);
        check_property_value(target, &sub_val, &sub_raw)?;
    }
    Ok(())
}

fn check_s01_gap(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `gap` value",
            "use `normal` or 1–2 CSS lengths/percentages",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unexpected number of `gap` values",
            "provide 1 or 2 CSS lengths/percentages",
        ));
    }
    for item in items {
        if as_ident_lower(item).as_deref() == Some("normal")
            || is_non_negative_length_percentage(item)
        {
            continue;
        }
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid `gap` length component",
            "use a non-negative CSS length, percentage, `calc(...)`, or `normal`",
        ));
    }
    Ok(())
}

fn check_s01_line_height(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("normal")
        || is_non_negative_length_percentage(value)
        || matches!(value, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
        || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
    {
        return Ok(());
    }
    Err(unsupported(
        "line-height",
        raw_value,
        "`line-height` expects `normal`, a non-negative number, length, or percentage",
        "use `normal`, a unitless ratio (e.g. `1.5`), or a length (e.g. `24px`)",
    ))
}

fn check_s01_font_weight(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if matches!(
        as_ident_lower(value).as_deref(),
        Some("normal" | "bold" | "bolder" | "lighter")
    ) || matches!(value, CssValue::Number(n) if n.is_finite() && (1.0..=1000.0).contains(n))
        || matches!(value, CssValue::Calc(e) if is_finite_calc_number(e))
    {
        return Ok(());
    }
    Err(unsupported(
        "font-weight",
        raw_value,
        "`font-weight` expects `normal`, `bold`, `bolder`, `lighter`, or a weight in `1..=1000`",
        "use `normal`, `bold`, or a numeric weight such as `500` or `600`",
    ))
}
