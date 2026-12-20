//! 排版、变换、滤镜、动画与交互长手属性求值与 [`ComputedStyle`] 写入。

use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, css_clamp_non_neg_unbounded, eval_css_qty, eval_length_px,
    format_css_number, format_css_px,
};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{
    ComputedStyle, ContainerTypeVal, FontSmoothingVal, FontVariantCapsVal, HyphensVal,
    ImageRenderingVal, Inherited, ListStylePositionVal, ObjectFitVal, OverflowWrapVal,
    PointerEventsVal, ResizeVal, ScrollbarWidthVal, SpacingVal, TabSizeVal, TextAlignVal,
    TextDecorationStyleVal, TextOverflowVal, TextTransformVal, TextWrapModeVal, TextWrapStyleVal,
    UserSelectVal, WebkitBoxOrientVal, WhiteSpaceCollapseVal, WordBreakVal,
};
use super::decl_validate_fn::{eval_color_scheme, is_valid_timing_fn};
use super::facts::{Environment, Facts, ResolveError};
use super::property::StandardProperty;
use super::resolve_apply::AppliedOutcome;
use super::resolve_apply_bg::{
    eval_background_or_mask_size, eval_border_spacing, eval_cursor_value, eval_mask_position,
    eval_non_neg_len_or_auto, eval_zoom,
};
use super::resolve_apply_eval::{
    eval_animation_iteration_count, eval_background_attachment_list, eval_background_image,
    eval_background_repeat_list, eval_blend_mode_list, eval_border_style, eval_border_width,
    eval_content_value, eval_font_size, eval_font_style, eval_font_variant_numeric,
    eval_font_weight, eval_integer, eval_line_height, eval_lp, eval_lp_or_auto,
    eval_object_position_value, eval_rotate, eval_scale, eval_scroll_snap_type,
    eval_single_image_fn, eval_text_decoration_line, eval_time_seconds, eval_transform_origin,
    eval_transform_text, eval_translate, format_animation_name, format_font_family,
    format_transition_property, format_value_with_lengths, format_will_change, set_eff_opt,
    set_eff_str, set_eff_val,
};
use super::resolve_apply_fx::{
    eval_box_shadow, eval_filter_list, eval_font_feature_settings, eval_font_variation_settings,
    eval_scroll_snap_align, eval_scrollbar_gutter, eval_text_indent, eval_text_shadow,
    eval_touch_action, extract_font_family_name, is_predefined_list_style_keyword,
};
use super::resolve_current_color::CurrentColorTemplate;
use super::resolve_current_color_compound::CompiledCompoundTemplate;
use super::resolve_format::format_timing_fn;
use super::resolve_format_fx::{
    eval_perspective_value, format_animation_range, format_animation_timeline,
    format_contain_value, format_keyword_value, format_vertical_align,
};
use super::shorthand::serialize_css_value_raw;
use super::types::{
    CascadeDirection, FixedFactor, FixedMs, FixedPercent, FixedPx, FontFamilyId, ForcedColorAdjust,
    GenericFontFamily, LengthPercentage, MathF64, OwnedFontFamilyItem, TextDecorationThicknessVal,
};

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_typography_and_effects(
    prop: StandardProperty,
    value: &CssValue,
    style: &mut ComputedStyle,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    facts: &Facts,
    inherited: &Inherited,
    env: &Environment,
    current_color_template: &mut Option<CurrentColorTemplate>,
) -> Result<Option<AppliedOutcome>, ResolveError> {
    use StandardProperty as P;
    let out = match prop {
        // --- Typography ---
        P::FontFamily => {
            let txt = format_font_family(value);
            let family_items = match value {
                CssValue::List {
                    separator: ListSeparator::Comma,
                    items,
                } => items.as_slice(),
                other => std::slice::from_ref(other),
            };
            let mut entries = Vec::with_capacity(family_items.len());
            for item in family_items {
                let fam = extract_font_family_name(item);
                if fam.is_empty() {
                    continue;
                }
                let is_quoted = matches!(item, CssValue::String(_));
                if !is_quoted && let Some(generic) = GenericFontFamily::from_css_keyword(&fam) {
                    entries.push(OwnedFontFamilyItem::Generic(generic));
                    continue;
                }
                if let Some(ref allowed) = env.registered_fonts
                    && !allowed.iter().any(|f| f.eq_ignore_ascii_case(&fam))
                {
                    return Err(ResolveError::UnknownFontFamily { family: fam });
                }
                entries.push(OwnedFontFamilyItem::Named(fam));
            }
            let id = FontFamilyId::try_intern_entries(&txt, entries)
                .map_err(|e| ResolveError::InternCapacity(e.to_string()))?;
            style.text.font_family = id;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::FontSize => {
            let Some((px, txt)) = eval_font_size(value, calc_ctx) else {
                return Ok(None);
            };
            style.text.font_size = px;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::FontWeight => {
            let parent_font_weight = inherited
                .font_weight_exact
                .map_or(f64::from(inherited.font_weight), MathF64::to_f64);
            let Some(w) = eval_font_weight(value, calc_ctx, parent_font_weight) else {
                return Ok(None);
            };
            let rounded = w.round();
            style.text.font_weight = rounded as u16;
            style.set_font_weight_exact(((w - rounded).abs() > 1e-9).then(|| MathF64::from_f64(w)));
            AppliedOutcome {
                color: None,
                css_text: format_css_number(w),
            }
        }
        P::FontStyle => {
            let Some((fs, cdeg, txt)) = eval_font_style(value, calc_ctx) else {
                return Ok(None);
            };
            style.text.font_style = fs;
            style.set_font_oblique_angle_cdeg(cdeg);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::FontStretch => {
            let pct = match value {
                CssValue::Ident(s) => match s.to_ascii_lowercase().as_str() {
                    "ultra-condensed" => 50.0,
                    "extra-condensed" => 62.5,
                    "condensed" => 75.0,
                    "semi-condensed" => 87.5,
                    "normal" => 100.0,
                    "semi-expanded" => 112.5,
                    "expanded" => 125.0,
                    "extra-expanded" => 150.0,
                    "ultra-expanded" => 200.0,
                    _ => return Ok(None),
                },
                _ => {
                    let is_calc = matches!(value, CssValue::Calc(_));
                    let Some(EvalQty::Percent(p)) = eval_css_qty(value, calc_ctx) else {
                        return Ok(None);
                    };
                    if !is_calc && (!p.is_finite() || p < 0.0) {
                        return Ok(None);
                    }
                    css_clamp_non_neg_unbounded(p)
                }
            };
            style.text.font_stretch = FixedPercent::from_f64_percent(pct);
            AppliedOutcome {
                color: None,
                css_text: format!("{}%", format_css_number(pct)),
            }
        }
        P::FontFeatureSettings => {
            let Some(val) = eval_font_feature_settings(value, calc_ctx) else {
                return Ok(None);
            };
            style.props.font_feature_settings = val.clone();
            AppliedOutcome {
                color: None,
                css_text: val.as_deref().unwrap_or("normal").to_owned(),
            }
        }
        P::FontVariationSettings => {
            let Some(val) = eval_font_variation_settings(value, calc_ctx) else {
                return Ok(None);
            };
            style.props.font_variation_settings = val.clone();
            AppliedOutcome {
                color: None,
                css_text: val.as_deref().unwrap_or("normal").to_owned(),
            }
        }
        P::FontVariantCaps => {
            let CssValue::Ident(kw) = value else {
                return Ok(None);
            };
            let Some(val) = FontVariantCapsVal::from_css(kw) else {
                return Ok(None);
            };
            style.text.font_variant_caps = val;
            AppliedOutcome {
                color: None,
                css_text: val.as_css_str().to_owned(),
            }
        }
        P::FontVariantNumeric => {
            let Some((flags, txt)) = eval_font_variant_numeric(value) else {
                return Ok(None);
            };
            style.text.font_variant_numeric = flags;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::LineHeight => {
            let Some((lh, exact, txt)) = eval_line_height(value, calc_ctx) else {
                return Ok(None);
            };
            style.text.line_height = lh;
            style.set_line_height_exact(exact);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::LetterSpacing | P::WordSpacing => {
            let (sp, txt) = if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal"))
            {
                let norm_txt = if prop == P::WordSpacing {
                    "0px"
                } else {
                    "normal"
                };
                (SpacingVal::Normal, norm_txt.to_owned())
            } else if let Some((lp, raw_txt)) = eval_lp(value, calc_ctx, false) {
                match lp {
                    LengthPercentage::Px(px) if px == FixedPx::ZERO => {
                        let norm_txt = if prop == P::WordSpacing {
                            "0px"
                        } else {
                            "normal"
                        };
                        (SpacingVal::Normal, norm_txt.to_owned())
                    }
                    LengthPercentage::Px(px) => (SpacingVal::Px(px), raw_txt),
                    LengthPercentage::Percent(p) => (SpacingVal::Percent(p), raw_txt),
                    other => (SpacingVal::Calc(other), raw_txt),
                }
            } else {
                return Ok(None);
            };
            if prop == P::LetterSpacing {
                style.text.letter_spacing = sp;
            } else {
                style.text.word_spacing = sp;
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextAlign => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.text_align = match lower.as_str() {
                "start" => TextAlignVal::Start,
                "end" => TextAlignVal::End,
                "left" => TextAlignVal::Left,
                "right" => TextAlignVal::Right,
                "center" => TextAlignVal::Center,
                "justify" => TextAlignVal::Justify,
                // CSS Text 3 `match-parent`（Chrome 158 未实现）：根元素计算为 `start`，
                // 非根元素将父级 `start`/`end` 按父级 `direction` 解析为物理 `left`/`right`，绝不序列化 `"match-parent"`。
                "match-parent" => {
                    if !inherited.from_parent && facts.is_root() {
                        TextAlignVal::Start
                    } else {
                        match (inherited.text_align, inherited.direction) {
                            (TextAlignVal::Start, CascadeDirection::Ltr)
                            | (TextAlignVal::End, CascadeDirection::Rtl) => TextAlignVal::Left,
                            (TextAlignVal::Start, CascadeDirection::Rtl)
                            | (TextAlignVal::End, CascadeDirection::Ltr) => TextAlignVal::Right,
                            (other, _) => other,
                        }
                    }
                }
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: style.text.text_align.as_css_str().to_owned(),
            }
        }
        P::TextIndent => {
            let Some((lp, txt)) = eval_text_indent(value, calc_ctx) else {
                return Ok(None);
            };
            style.text.text_indent = lp;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextTransform => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.text_transform = match lower.as_str() {
                "none" => TextTransformVal::None,
                "uppercase" => TextTransformVal::Uppercase,
                "lowercase" => TextTransformVal::Lowercase,
                "capitalize" => TextTransformVal::Capitalize,
                "full-width" | "full-size-kana" => TextTransformVal::None,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::TextOverflow => match value {
            CssValue::Ident(s) => {
                let lower = s.to_ascii_lowercase();
                style.text.text_overflow = match lower.as_str() {
                    "clip" => TextOverflowVal::Clip,
                    "ellipsis" => TextOverflowVal::Ellipsis,
                    _ => return Ok(None),
                };
                AppliedOutcome {
                    color: None,
                    css_text: lower,
                }
            }
            CssValue::String(s) => {
                style.text.text_overflow = TextOverflowVal::Clip;
                AppliedOutcome {
                    color: None,
                    css_text: super::resolve_custom::escape_css_string_literal(s),
                }
            }
            _ => return Ok(None),
        },
        P::TextDecorationLine => {
            let Some((flags, txt)) = eval_text_decoration_line(value) else {
                return Ok(None);
            };
            style.text.text_decoration_line = flags;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextDecorationStyle => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.text_decoration_style = match lower.as_str() {
                "solid" => TextDecorationStyleVal::Solid,
                "double" => TextDecorationStyleVal::Double,
                "dotted" => TextDecorationStyleVal::Dotted,
                "dashed" => TextDecorationStyleVal::Dashed,
                "wavy" => TextDecorationStyleVal::Wavy,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::TextDecorationThickness => {
            let (v, txt) = match value {
                CssValue::Ident(s) if s.eq_ignore_ascii_case("from-font") => {
                    (TextDecorationThicknessVal::FromFont, "from-font".to_owned())
                }
                _ => {
                    let Some((lp, t)) = eval_lp_or_auto(value, calc_ctx, false) else {
                        return Ok(None);
                    };
                    (TextDecorationThicknessVal::from_lp_or_auto(lp), t)
                }
            };
            style.text.text_decoration_thickness = v;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextUnderlineOffset => {
            let Some((v, txt)) = eval_lp_or_auto(value, calc_ctx, false) else {
                return Ok(None);
            };
            style.text.text_underline_offset = v;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextWrapMode => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.text_wrap_mode = match lower.as_str() {
                "wrap" => TextWrapModeVal::Wrap,
                "nowrap" => TextWrapModeVal::Nowrap,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::TextWrapStyle => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.text_wrap_style = match lower.as_str() {
                "auto" => TextWrapStyleVal::Auto,
                "balance" => TextWrapStyleVal::Balance,
                "pretty" => TextWrapStyleVal::Pretty,
                "stable" => TextWrapStyleVal::Stable,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::WhiteSpaceCollapse => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.white_space_collapse = match lower.as_str() {
                "collapse" => WhiteSpaceCollapseVal::Collapse,
                "preserve" => WhiteSpaceCollapseVal::Preserve,
                "preserve-breaks" => WhiteSpaceCollapseVal::PreserveBreaks,
                "preserve-spaces" => WhiteSpaceCollapseVal::PreserveSpaces,
                "break-spaces" => WhiteSpaceCollapseVal::BreakSpaces,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::WordBreak => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.word_break = match lower.as_str() {
                "normal" => WordBreakVal::Normal,
                "break-all" => WordBreakVal::BreakAll,
                "keep-all" => WordBreakVal::KeepAll,
                "auto-phrase" => WordBreakVal::AutoPhrase,
                "break-word" => WordBreakVal::Normal,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::OverflowWrap => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.overflow_wrap = match lower.as_str() {
                "normal" => OverflowWrapVal::Normal,
                "break-word" => OverflowWrapVal::BreakWord,
                "anywhere" => OverflowWrapVal::Anywhere,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::Hyphens => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.hyphens = match lower.as_str() {
                "manual" => HyphensVal::Manual,
                "none" => HyphensVal::None,
                "auto" => HyphensVal::Auto,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::TabSize => {
            let is_calc = matches!(value, CssValue::Calc(_));
            match eval_css_qty(value, calc_ctx) {
                Some(EvalQty::Number(n)) if is_calc || (n.is_finite() && n >= 0.0) => {
                    let clamped = css_clamp_non_neg_unbounded(n);
                    style.text.tab_size = TabSizeVal::Number(FixedFactor::from_f64(clamped));
                    AppliedOutcome {
                        color: None,
                        css_text: format_css_number(clamped),
                    }
                }
                Some(EvalQty::Px(px))
                    if is_calc
                        || (!px.is_nan()
                            && px >= 0.0
                            && !matches!(value, CssValue::Dimension { value: v, .. } if !v.is_finite())) =>
                {
                    let clamped = css_clamp_non_neg_unbounded(px);
                    style.text.tab_size = TabSizeVal::Px(FixedPx::from_f64_px(clamped));
                    AppliedOutcome {
                        color: None,
                        css_text: format_css_px(clamped),
                    }
                }
                _ => return Ok(None),
            }
        }
        P::WebkitFontSmoothing => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.font_smoothing = match lower.as_str() {
                "auto" | "subpixel-antialiased" => FontSmoothingVal::Auto,
                "antialiased" => FontSmoothingVal::Antialiased,
                "none" => FontSmoothingVal::None,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::WebkitHyphens | P::MozOsxFontSmoothing | P::WebkitBackdropFilter => return Ok(None),
        P::WebkitLineClamp => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
                style.text.line_clamp = 0;
                AppliedOutcome {
                    color: None,
                    css_text: "none".to_owned(),
                }
            } else if let Some(n) = eval_integer(value, calc_ctx) {
                let is_calc = matches!(value, CssValue::Calc(_));
                if n < 1 && !is_calc {
                    return Ok(None);
                }
                let clamped_u16 = n.clamp(1, i32::from(u16::MAX));
                style.text.line_clamp = clamped_u16 as u16;
                AppliedOutcome {
                    color: None,
                    css_text: format_css_number(f64::from(n.max(1))),
                }
            } else {
                return Ok(None);
            }
        }

        // --- Outline / Opacity / Shadows / Paint ---
        P::OutlineWidth => {
            let Some((px, txt)) = eval_border_width(value, calc_ctx) else {
                return Ok(None);
            };
            style.paint.outline_width = px;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::OutlineStyle => {
            let Some((st, txt)) = eval_border_style(value, true) else {
                return Ok(None);
            };
            style.paint.outline_style = st;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::OutlineOffset => {
            let Some(px) = eval_length_px(value, calc_ctx) else {
                return Ok(None);
            };
            style.paint.outline_offset = FixedPx::from_f64_px(px);
            AppliedOutcome {
                color: None,
                css_text: format_css_px(px),
            }
        }
        P::Opacity => {
            let val = match eval_css_qty(value, calc_ctx) {
                Some(EvalQty::Number(n)) => n,
                Some(EvalQty::Percent(p)) => p / 100.0,
                _ => return Ok(None),
            };
            let clamped = if val.is_nan() {
                if matches!(value, CssValue::Calc(_)) {
                    0.0
                } else {
                    return Ok(None);
                }
            } else {
                val.clamp(0.0, 1.0)
            };
            style.paint.opacity = FixedFactor::from_f64(clamped);
            AppliedOutcome {
                color: None,
                css_text: format_css_number(clamped),
            }
        }
        P::BoxShadow => {
            let Some((layers, txt, tmpl)) = eval_box_shadow(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            *current_color_template = tmpl;
            style.paint.box_shadow = layers;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextShadow => {
            let Some((layers, txt, tmpl)) = eval_text_shadow(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            *current_color_template = tmpl;
            style.paint.text_shadow = layers;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BackgroundImage
        | P::BackgroundPositionX
        | P::BackgroundPositionY
        | P::BackgroundRepeat
        | P::BackgroundOrigin
        | P::BackgroundClip
        | P::BackgroundSize => {
            let Some(txt) = super::computed_bg::apply_background_layer_prop(
                prop,
                value,
                style,
                calc_ctx,
                color_ctx,
                current_color_template,
            ) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BackgroundAttachment => {
            let Some((att, txt)) = eval_background_attachment_list(value) else {
                return Ok(None);
            };
            style.paint.background_attachment = att;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BackgroundBlendMode | P::MixBlendMode => {
            let is_bg = prop == P::BackgroundBlendMode;
            let Some(parsed) = eval_blend_mode_list(value, is_bg, !is_bg) else {
                return Ok(None);
            };
            if is_bg {
                style.paint.background_blend_mode = parsed.first;
                style
                    .paint
                    .set_bg_layer(parsed.multi, |b, x| b.blend_modes = x);
            } else {
                set_eff_val(style, parsed.first, |e, x| e.mix_blend_mode = x);
            }
            AppliedOutcome {
                color: None,
                css_text: parsed.text,
            }
        }

        // --- Effects / Transforms / Filter / Motion ---
        P::Translate => {
            let Some((val, txt)) = eval_translate(value, calc_ctx) else {
                return Ok(None);
            };
            set_eff_opt(style, val, |e, x| e.translate = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Scale => {
            let Some((val, txt)) = eval_scale(value, calc_ctx) else {
                return Ok(None);
            };
            set_eff_opt(style, val, |e, x| e.scale = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Rotate => {
            let Some((val, txt)) = eval_rotate(value, calc_ctx) else {
                return Ok(None);
            };
            set_eff_opt(style, val, |e, x| e.rotate = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Transform => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = eval_transform_text(value, calc_ctx);
            let ops = super::computed_typed::eval_transform_2d_ops(value, calc_ctx);
            set_eff_str(style, &txt, "none", |e, x| e.transform = x);
            set_eff_opt(style, ops, |e, x| e.transform_ops = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransformOrigin => {
            let Some((origin, txt)) = eval_transform_origin(value, calc_ctx) else {
                return Ok(None);
            };
            set_eff_opt(style, origin, |e, x| e.transform_origin = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransformBox => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let Some(tb) = super::computed::TransformBoxVal::from_css(s) else {
                return Ok(None);
            };
            set_eff_val(style, tb, |e, x| e.transform_box = x);
            AppliedOutcome {
                color: None,
                css_text: tb.as_css_str().to_owned(),
            }
        }
        P::Filter | P::BackdropFilter => {
            let allow_url =
                env.capability.profile() != super::capability::CapabilityProfile::Current;
            let Some((txt, ops, tmpl)) = eval_filter_list(value, calc_ctx, color_ctx, allow_url)
            else {
                return Ok(None);
            };
            *current_color_template = tmpl;
            if prop == P::Filter {
                set_eff_str(style, &txt, "none", |e, x| e.filter = x);
                set_eff_opt(style, ops, |e, x| e.filter_ops = x);
            } else {
                set_eff_str(style, &txt, "none", |e, x| e.backdrop_filter = x);
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ClipPath => match super::clip_path_ir::apply_clip_path(style, value, calc_ctx) {
            Some(out) => out,
            None => return Ok(None),
        },
        P::WillChange => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = format_will_change(value);
            set_eff_str(style, &txt, "auto", |e, x| e.will_change = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransitionDuration | P::TransitionDelay | P::AnimationDuration | P::AnimationDelay => {
            let non_neg = matches!(prop, P::TransitionDuration | P::AnimationDuration);
            let allow_auto = prop == P::AnimationDuration;
            let Some((ms, txt)) = eval_time_seconds(value, calc_ctx, non_neg, allow_auto) else {
                return Ok(None);
            };
            match prop {
                P::TransitionDuration => set_eff_val(style, ms, |e, x| e.transition_duration = x),
                P::TransitionDelay => set_eff_val(style, ms, |e, x| e.transition_delay = x),
                P::AnimationDuration => {
                    let is_current =
                        env.capability.profile() == super::capability::CapabilityProfile::Current;
                    // 单层 `auto` 是 CSS Animations 2 初始值，归一回未显式声明态以保持 `ComputedStyle` 结构 `Eq`。
                    if txt == "auto" {
                        set_eff_val(style, FixedMs::ZERO, |e, x| e.animation_duration = x);
                        if let Some(c) = style.cssom.as_deref_mut() {
                            c.animation_duration_explicit = false;
                            c.animation_duration_unresolved = None;
                        }
                    } else {
                        set_eff_val(style, ms, |e, x| e.animation_duration = x);
                        if !is_current {
                            let c = style.cssom_mut();
                            c.animation_duration_explicit = true;
                            c.animation_duration_unresolved = txt
                                .split(", ")
                                .any(|part| part == "auto")
                                .then(|| Arc::from(txt.as_str()));
                        }
                    }
                }
                P::AnimationDelay => set_eff_val(style, ms, |e, x| e.animation_delay = x),
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransitionProperty => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = format_transition_property(value);
            let mask = super::computed_typed::eval_transition_property_mask(value);
            set_eff_str(style, &txt, "all", |e, x| e.transition_property = x);
            set_eff_val(style, mask, |e, x| e.transition_property_mask = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransitionTimingFunction | P::AnimationTimingFunction => {
            if !is_valid_timing_fn(value) {
                return Ok(None);
            }
            let txt = format_timing_fn(value, calc_ctx);
            if prop == P::TransitionTimingFunction {
                let easing = super::computed_typed::eval_transition_easing_typed(value, calc_ctx)
                    .filter(|e| *e != super::computed_typed::TransitionEasing::EASE);
                set_eff_str(style, &txt, "ease", |e, x| e.transition_timing_function = x);
                set_eff_opt(style, easing, |e, x| e.transition_easing = x);
            } else {
                let easing = super::computed_typed::eval_transition_easing_typed(value, calc_ctx)
                    .filter(|e| *e != super::computed_typed::TransitionEasing::EASE);
                set_eff_str(style, &txt, "ease", |e, x| e.animation_timing_function = x);
                set_eff_opt(style, easing, |e, x| e.animation_easing = x);
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationName => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = format_animation_name(value);
            let builtin = super::computed_typed::eval_builtin_animation_name(value);
            set_eff_str(style, &txt, "none", |e, x| e.animation_name = x);
            set_eff_val(style, builtin, |e, x| e.builtin_animation = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationIterationCount => {
            let Some(txt) = eval_animation_iteration_count(value, calc_ctx) else {
                return Ok(None);
            };
            set_eff_str(style, &txt, "1", |e, x| e.animation_iteration_count = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationDirection => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            set_eff_str(style, &txt, "normal", |e, x| e.animation_direction = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationFillMode => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            set_eff_str(style, &txt, "none", |e, x| e.animation_fill_mode = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationPlayState => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            set_eff_str(style, &txt, "running", |e, x| e.animation_play_state = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Interaction / Scroll / Lists / Content / Forced Colors ---
        P::Cursor => {
            let Some((cursor, txt)) = eval_cursor_value(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            style.props.cursor = cursor;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::PointerEvents => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.pointer_events = match lower.as_str() {
                "none" => PointerEventsVal::None,
                "auto" | "visiblepainted" | "visiblefill" | "visiblestroke" | "visible"
                | "painted" | "fill" | "stroke" | "all" | "bounding-box" => PointerEventsVal::Auto,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::UserSelect | P::WebkitUserSelect => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.user_select = match lower.as_str() {
                "auto" => UserSelectVal::Auto,
                "none" => UserSelectVal::None,
                "text" => UserSelectVal::Text,
                "all" => UserSelectVal::All,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::Resize => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.resize = match lower.as_str() {
                "none" => ResizeVal::None,
                "both" => ResizeVal::Both,
                "horizontal" | "inline" => ResizeVal::Horizontal,
                "vertical" | "block" => ResizeVal::Vertical,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ScrollMarginTop | P::ScrollMarginRight | P::ScrollMarginBottom | P::ScrollMarginLeft => {
            let Some(px) = eval_length_px(value, calc_ctx) else {
                return Ok(None);
            };
            let fpx = FixedPx::from_f64_px(px);
            match prop {
                P::ScrollMarginTop => style.props.scroll_margin.top = fpx,
                P::ScrollMarginRight => style.props.scroll_margin.right = fpx,
                P::ScrollMarginBottom => style.props.scroll_margin.bottom = fpx,
                P::ScrollMarginLeft => style.props.scroll_margin.left = fpx,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: format_css_px(px),
            }
        }
        P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft => {
            let Some((v, txt)) = eval_lp_or_auto(value, calc_ctx, true) else {
                return Ok(None);
            };
            match prop {
                P::ScrollPaddingTop => style.props.scroll_padding.top = v,
                P::ScrollPaddingRight => style.props.scroll_padding.right = v,
                P::ScrollPaddingBottom => style.props.scroll_padding.bottom = v,
                P::ScrollPaddingLeft => style.props.scroll_padding.left = v,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ScrollSnapType => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = eval_scroll_snap_type(value);
            style.props.scroll_snap_type = (txt != "none").then(|| Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ScrollSnapAlign => {
            let Some(txt) = eval_scroll_snap_align(value) else {
                return Ok(None);
            };
            style.props.scroll_snap_align = (txt != "none").then(|| Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TouchAction => {
            let Some(txt) = eval_touch_action(value) else {
                return Ok(None);
            };
            style.props.touch_action = (txt != "auto").then(|| Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ListStyleType => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            let txt = match value {
                CssValue::String(s) => super::resolve_custom::escape_css_string_literal(s),
                other => {
                    if let Some(sym) = super::resolve_apply_fx::format_canonical_symbols_fn(other) {
                        sym
                    } else if let Some(s) = super::value::extract_ident_text(other) {
                        let lower = s.to_ascii_lowercase();
                        if is_predefined_list_style_keyword(&lower) {
                            lower
                        } else {
                            zenui_css::at_rule::escape_css_ident(&s)
                        }
                    } else {
                        serialize_css_value_raw(other)
                    }
                }
            };
            style.props.list_style_type = (txt != "disc").then(|| Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ListStylePosition => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.list_style_position = match lower.as_str() {
                "outside" => ListStylePositionVal::Outside,
                "inside" => ListStylePositionVal::Inside,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::Content => {
            let Some((txt, typed, tmpl)) = eval_content_value(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            *current_color_template = tmpl;
            style.props.content = (txt != "normal").then(|| Arc::from(txt.as_str()));
            style.props.content_val = typed;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ForcedColorAdjust => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.forced_color_adjust = match lower.as_str() {
                "auto" => ForcedColorAdjust::Auto,
                "none" => ForcedColorAdjust::None,
                "preserve-parent-color" => ForcedColorAdjust::PreserveParentColor,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ColorScheme => {
            let Some(scheme_val) = eval_color_scheme(value) else {
                return Ok(None);
            };
            style.props.color_scheme = scheme_val.clone();
            AppliedOutcome {
                color: None,
                css_text: scheme_val.as_deref().unwrap_or("normal").to_owned(),
            }
        }
        P::ScrollbarColor => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.props.scrollbar_color = None;
                AppliedOutcome {
                    color: None,
                    css_text: "auto".to_owned(),
                }
            } else if let CssValue::List {
                separator: ListSeparator::Space,
                items,
            } = value
                && items.len() == 2
                && let (Some(thumb), Some(track)) = (
                    eval_css_color(&items[0], color_ctx),
                    eval_css_color(&items[1], color_ctx),
                )
            {
                *current_color_template = CompiledCompoundTemplate::from_scrollbar_color(
                    &items[0], &items[1], thumb, track, color_ctx,
                );
                style.props.scrollbar_color = Some((thumb.to_rgba8(), track.to_rgba8()));
                AppliedOutcome {
                    color: None,
                    css_text: format!("{} {}", thumb.to_css_string(), track.to_css_string()),
                }
            } else {
                return Ok(None);
            }
        }
        P::ScrollbarWidth => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.scrollbar_width = match lower.as_str() {
                "auto" => ScrollbarWidthVal::Auto,
                "thin" => ScrollbarWidthVal::Thin,
                "none" => ScrollbarWidthVal::None,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ObjectFit => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.paint.object_fit = match lower.as_str() {
                "fill" => ObjectFitVal::Fill,
                "contain" => ObjectFitVal::Contain,
                "cover" => ObjectFitVal::Cover,
                "none" => ObjectFitVal::None,
                "scale-down" => ObjectFitVal::ScaleDown,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ObjectPosition => {
            let Some(txt) = eval_object_position_value(value, calc_ctx) else {
                return Ok(None);
            };
            style.paint.object_position = (txt != "50% 50%").then(|| Arc::from(txt.as_str()));
            style.paint.object_position_val =
                super::computed_typed::eval_object_position_typed(value, calc_ctx)
                    .unwrap_or_default();
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ContainerType => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.container_type = match lower.as_str() {
                "normal" => ContainerTypeVal::Normal,
                "size" => ContainerTypeVal::Size,
                "inline-size" => ContainerTypeVal::InlineSize,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ContainerName => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
                style.props.container_name = None;
                AppliedOutcome {
                    color: None,
                    css_text: "none".to_owned(),
                }
            } else {
                let items = match value {
                    CssValue::List {
                        separator: ListSeparator::Space,
                        items,
                    } => items.as_slice(),
                    other => std::slice::from_ref(other),
                };
                if items.is_empty() {
                    return Ok(None);
                }
                let mut names = Vec::with_capacity(items.len());
                for item in items {
                    let Some(name) = super::value::extract_custom_ident_excluding(
                        item,
                        &["none", "and", "not", "or"],
                    ) else {
                        return Ok(None);
                    };
                    names.push(zenui_css::at_rule::escape_css_ident(&name));
                }
                let txt = names.join(" ");
                style.props.container_name = Some(Arc::from(txt.as_str()));
                AppliedOutcome {
                    color: None,
                    css_text: txt,
                }
            }
        }
        P::ImageRendering => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.image_rendering = match lower.as_str() {
                "auto" | "smooth" | "high-quality" | "-webkit-optimize-contrast" => {
                    ImageRenderingVal::Auto
                }
                "crisp-edges" => ImageRenderingVal::CrispEdges,
                "pixelated" => ImageRenderingVal::Pixelated,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ColumnCount => {
            let txt = if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                "auto".to_owned()
            } else if let Some(n) = eval_integer(value, calc_ctx) {
                let is_calc = matches!(value, CssValue::Calc(_));
                if !is_calc && n < 1 {
                    return Ok(None);
                }
                n.clamp(1, i32::from(u16::MAX)).to_string()
            } else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ListStyleImage => {
            let txt = if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
                "none".to_owned()
            } else {
                let Some((img, tmpl)) = eval_single_image_fn(value, calc_ctx, color_ctx) else {
                    return Ok(None);
                };
                *current_color_template = CompiledCompoundTemplate::from_single_image(tmpl);
                img
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::MaskImage => {
            let Some((_, txt, tmpl)) = eval_background_image(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            *current_color_template = CompiledCompoundTemplate::from_image_list(tmpl);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::MaskSize => {
            let Some(txt) = eval_background_or_mask_size(value, calc_ctx) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ColumnWidth | P::ColumnHeight => {
            let Some(txt) = eval_non_neg_len_or_auto(value, calc_ctx) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BorderSpacing => {
            let Some(txt) = eval_border_spacing(value, calc_ctx) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::MaskPosition => {
            let Some(txt) = eval_mask_position(value, calc_ctx) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Zoom => {
            let Some(txt) = eval_zoom(value, calc_ctx) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::VerticalAlign => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            AppliedOutcome {
                color: None,
                css_text: format_vertical_align(value, calc_ctx),
            }
        }
        P::AnimationTimeline => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            AppliedOutcome {
                color: None,
                css_text: format_animation_timeline(value, calc_ctx),
            }
        }
        P::AnimationRangeStart | P::AnimationRangeEnd => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            AppliedOutcome {
                color: None,
                css_text: format_animation_range(value, calc_ctx, prop == P::AnimationRangeEnd),
            }
        }
        P::Contain => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            AppliedOutcome {
                color: None,
                css_text: format_contain_value(value),
            }
        }
        P::MaskRepeat => {
            let Some((_, css_text)) = eval_background_repeat_list(value) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text,
            }
        }
        P::ScrollbarGutter => {
            let Some(css_text) = eval_scrollbar_gutter(value) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text,
            }
        }
        P::Perspective => {
            let Some(css_text) = eval_perspective_value(value, calc_ctx) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text,
            }
        }
        P::PerspectiveOrigin => {
            let Some(css_text) = eval_object_position_value(value, calc_ctx) else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text,
            }
        }
        P::Appearance
        | P::BackfaceVisibility
        | P::BorderCollapse
        | P::BoxDecorationBreak
        | P::WebkitBoxDecorationBreak
        | P::BreakAfter
        | P::BreakBefore
        | P::BreakInside
        | P::CaptionSide
        | P::InterpolateSize
        | P::ColumnWrap
        | P::FieldSizing
        | P::MaskClip
        | P::MaskComposite
        | P::MaskMode
        | P::MaskOrigin
        | P::MaskType
        | P::ScrollBehavior
        | P::ScrollSnapStop
        | P::TableLayout
        | P::TransformStyle
        | P::TransitionBehavior => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            AppliedOutcome {
                color: None,
                css_text: format_keyword_value(value),
            }
        }
        P::WebkitBoxOrient => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let orient = match s.to_ascii_lowercase().as_str() {
                "horizontal" => WebkitBoxOrientVal::Horizontal,
                "vertical" => WebkitBoxOrientVal::Vertical,
                "inline-axis" => WebkitBoxOrientVal::InlineAxis,
                "block-axis" => WebkitBoxOrientVal::BlockAxis,
                _ => return Ok(None),
            };
            style.webkit_box_orient = orient;
            AppliedOutcome {
                color: None,
                css_text: orient.as_css_str().to_owned(),
            }
        }
        _ => {
            if !super::decl_validate::is_valid_physical_longhand(prop, value, None) {
                return Ok(None);
            }
            AppliedOutcome {
                color: None,
                css_text: format_value_with_lengths(value, calc_ctx),
            }
        }
    };
    Ok(Some(out))
}
