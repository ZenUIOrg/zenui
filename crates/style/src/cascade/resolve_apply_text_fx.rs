//! 排版、变换、滤镜、动画与交互长手属性求值与 [`ComputedStyle`] 写入。

use std::borrow::Cow;
use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, css_clamp_non_neg_unbounded, eval_css_qty, eval_length_px,
    format_css_number, format_css_px,
};
use super::color_eval::{ColorEvalCtx, eval_css_color};
use super::computed::{
    ComputedStyle, ContainerTypeVal, FontFeatureSettingsId, FontSmoothingVal, FontVariantCapsVal,
    FontVariationSettingsId, HyphensVal, ImageRenderingVal, Inherited, ListStylePositionVal,
    ObjectFitVal, OverflowWrapVal, PointerEventsVal, ResizeVal, ScrollbarWidthVal, SpacingVal,
    TabSizeVal, TextAlignVal, TextDecorationStyleVal, TextOverflowStringId, TextOverflowVal,
    TextTransformVal, TextWrapModeVal, TextWrapStyleVal, UserSelectVal, WebkitBoxOrientVal,
    WhiteSpaceCollapseVal, WordBreakVal,
};
use super::decl_validate_fn::eval_color_scheme;
use super::facts::{Environment, Facts, ResolveError};
use super::property::StandardProperty;
use super::resolve_apply::{AppliedOutcome, ascii_lower_cow, opt_cow_text, opt_static_text};
use super::resolve_apply_bg::{
    eval_border_spacing, eval_cursor_value, eval_non_neg_len_or_auto, eval_zoom,
};
use super::resolve_apply_eval::{
    eval_background_attachment_list, eval_blend_mode_list, eval_border_style_opt_text,
    eval_border_width_opt_text, eval_content_value, eval_font_size_opt_text, eval_font_style,
    eval_font_variant_numeric, eval_font_weight, eval_integer, eval_line_height_opt_text,
    eval_lp_opt_text, eval_lp_or_auto_opt_text, eval_object_position_value, eval_rotate,
    eval_scale, eval_single_image_fn, eval_text_decoration_line, eval_transform_origin,
    eval_transform_text, eval_translate, format_font_family, format_value_with_lengths,
    format_will_change, set_eff_opt, set_eff_str, set_eff_val,
};
use super::resolve_apply_fx::{
    eval_box_shadow, eval_filter_list, eval_font_feature_settings, eval_font_variation_settings,
    eval_text_indent, eval_text_shadow, eval_touch_action, extract_font_family_name,
    is_predefined_list_style_keyword,
};
use super::resolve_current_color::CurrentColorTemplate;
use super::resolve_current_color_compound::CompiledCompoundTemplate;
use super::resolve_format_fx::{
    eval_perspective_value, format_animation_range, format_animation_timeline,
    format_keyword_value, format_vertical_align,
};
use super::scroll_types::{
    parse_scroll_behavior, parse_scroll_snap_align, parse_scroll_snap_stop, parse_scroll_snap_type,
    parse_scrollbar_gutter,
};
use super::shorthand::serialize_css_value_raw;
use super::types::{
    CascadeDirection, FixedFactor, FixedPercent, FixedPx, FontFamilyId, ForcedColorAdjust,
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
    need_text: bool,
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
            let Some((px, txt)) = eval_font_size_opt_text(value, calc_ctx, need_text) else {
                return Ok(None);
            };
            style.text.font_size = px;
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::FontWeight => {
            let parent_font_weight = inherited
                .font_weight_exact()
                .map_or(f64::from(inherited.font_weight), MathF64::to_f64);
            let Some(w) = eval_font_weight(value, calc_ctx, parent_font_weight) else {
                return Ok(None);
            };
            let rounded = w.round();
            style.text.font_weight = rounded as u16;
            style.set_font_weight_exact(((w - rounded).abs() > 1e-9).then(|| MathF64::from_f64(w)));
            AppliedOutcome {
                color: None,
                css_text: if need_text {
                    format_css_number(w)
                } else {
                    String::new()
                },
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
            let Some((val, entries)) = eval_font_feature_settings(value, calc_ctx) else {
                return Ok(None);
            };
            if entries.len() > super::text_types::MAX_INTERNED_FONT_SETTINGS_ENTRIES {
                return Ok(None);
            }
            let css = val.as_deref().unwrap_or("normal");
            let id = FontFeatureSettingsId::try_intern_with_css(css, &entries)
                .map_err(|e| ResolveError::InternCapacity(e.to_string()))?;
            style.text.font_features = id;
            AppliedOutcome {
                color: None,
                css_text: css.to_owned(),
            }
        }
        P::FontVariationSettings => {
            let Some((val, entries)) = eval_font_variation_settings(value, calc_ctx) else {
                return Ok(None);
            };
            if entries.len() > super::text_types::MAX_INTERNED_FONT_SETTINGS_ENTRIES {
                return Ok(None);
            }
            let css = val.as_deref().unwrap_or("normal");
            let id = FontVariationSettingsId::try_intern_with_css(css, &entries)
                .map_err(|e| ResolveError::InternCapacity(e.to_string()))?;
            style.text.font_variations = id;
            AppliedOutcome {
                color: None,
                css_text: css.to_owned(),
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
                css_text: opt_static_text(val.as_css_str(), need_text),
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
            let Some((lh, exact, txt)) = eval_line_height_opt_text(value, calc_ctx, need_text)
            else {
                return Ok(None);
            };
            style.text.line_height = lh;
            style.set_line_height_exact(exact);
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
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
                (SpacingVal::Normal, Cow::Borrowed(norm_txt))
            } else if let Some((lp, raw_txt)) = eval_lp_opt_text(value, calc_ctx, false, need_text)
            {
                match lp {
                    LengthPercentage::Px(px) if px == FixedPx::ZERO => {
                        let norm_txt = if prop == P::WordSpacing {
                            "0px"
                        } else {
                            "normal"
                        };
                        (SpacingVal::Normal, Cow::Borrowed(norm_txt))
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
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::TextAlign => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            style.text.text_align = match lower.as_ref() {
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
                css_text: opt_static_text(style.text.text_align.as_css_str(), need_text),
            }
        }
        P::TextIndent => {
            let Some((lp, flags, txt)) = eval_text_indent(value, calc_ctx) else {
                return Ok(None);
            };
            style.text.text_indent = lp;
            style.text.text_indent_flags = flags;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextTransform => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "none" => (TextTransformVal::None, "none"),
                "uppercase" => (TextTransformVal::Uppercase, "uppercase"),
                "lowercase" => (TextTransformVal::Lowercase, "lowercase"),
                "capitalize" => (TextTransformVal::Capitalize, "capitalize"),
                "full-width" => (TextTransformVal::FullWidth, "full-width"),
                "full-size-kana" => (TextTransformVal::FullSizeKana, "full-size-kana"),
                _ => return Ok(None),
            };
            style.text.text_transform = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::TextOverflow => match value {
            CssValue::Ident(s) => {
                let (val, canon) = if s.eq_ignore_ascii_case("clip") {
                    (TextOverflowVal::Clip, "clip")
                } else if s.eq_ignore_ascii_case("ellipsis") {
                    (TextOverflowVal::Ellipsis, "ellipsis")
                } else {
                    return Ok(None);
                };
                style.text.text_overflow = val;
                AppliedOutcome {
                    color: None,
                    css_text: opt_static_text(canon, need_text),
                }
            }
            CssValue::String(s) => {
                if s.len() > super::text_types::MAX_INTERNED_TEXT_OVERFLOW_BYTES {
                    return Ok(None);
                }
                let id = TextOverflowStringId::try_intern(s)
                    .map_err(|e| ResolveError::InternCapacity(e.to_string()))?;
                style.text.text_overflow = TextOverflowVal::Custom(id);
                AppliedOutcome {
                    color: None,
                    css_text: if need_text {
                        super::resolve_custom::escape_css_string_literal(s)
                    } else {
                        String::new()
                    },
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
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "solid" => (TextDecorationStyleVal::Solid, "solid"),
                "double" => (TextDecorationStyleVal::Double, "double"),
                "dotted" => (TextDecorationStyleVal::Dotted, "dotted"),
                "dashed" => (TextDecorationStyleVal::Dashed, "dashed"),
                "wavy" => (TextDecorationStyleVal::Wavy, "wavy"),
                _ => return Ok(None),
            };
            style.text.text_decoration_style = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::TextDecorationThickness => {
            let (v, txt) = match value {
                CssValue::Ident(s) if s.eq_ignore_ascii_case("from-font") => (
                    TextDecorationThicknessVal::FromFont,
                    Cow::Borrowed("from-font"),
                ),
                _ => {
                    let Some((lp, t)) = eval_lp_or_auto_opt_text(value, calc_ctx, false, need_text)
                    else {
                        return Ok(None);
                    };
                    (TextDecorationThicknessVal::from_lp_or_auto(lp), t)
                }
            };
            style.text.text_decoration_thickness = v;
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::TextUnderlineOffset => {
            let Some((v, txt)) = eval_lp_or_auto_opt_text(value, calc_ctx, false, need_text) else {
                return Ok(None);
            };
            style.text.text_underline_offset = v;
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::TextWrapMode => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let (val, canon) = if s.eq_ignore_ascii_case("wrap") {
                (TextWrapModeVal::Wrap, "wrap")
            } else if s.eq_ignore_ascii_case("nowrap") {
                (TextWrapModeVal::Nowrap, "nowrap")
            } else {
                return Ok(None);
            };
            style.text.text_wrap_mode = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::TextWrapStyle => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "auto" => (TextWrapStyleVal::Auto, "auto"),
                "balance" => (TextWrapStyleVal::Balance, "balance"),
                "pretty" => (TextWrapStyleVal::Pretty, "pretty"),
                "stable" => (TextWrapStyleVal::Stable, "stable"),
                _ => return Ok(None),
            };
            style.text.text_wrap_style = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::WhiteSpaceCollapse => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "collapse" => (WhiteSpaceCollapseVal::Collapse, "collapse"),
                "preserve" => (WhiteSpaceCollapseVal::Preserve, "preserve"),
                "preserve-breaks" => (WhiteSpaceCollapseVal::PreserveBreaks, "preserve-breaks"),
                "preserve-spaces" => (WhiteSpaceCollapseVal::PreserveSpaces, "preserve-spaces"),
                "break-spaces" => (WhiteSpaceCollapseVal::BreakSpaces, "break-spaces"),
                _ => return Ok(None),
            };
            style.text.white_space_collapse = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::WordBreak => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "normal" => (WordBreakVal::Normal, "normal"),
                "break-all" => (WordBreakVal::BreakAll, "break-all"),
                "keep-all" => (WordBreakVal::KeepAll, "keep-all"),
                "auto-phrase" => (WordBreakVal::AutoPhrase, "auto-phrase"),
                "break-word" => (WordBreakVal::Normal, "break-word"),
                _ => return Ok(None),
            };
            style.text.word_break = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::OverflowWrap => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "normal" => (OverflowWrapVal::Normal, "normal"),
                "break-word" => (OverflowWrapVal::BreakWord, "break-word"),
                "anywhere" => (OverflowWrapVal::Anywhere, "anywhere"),
                _ => return Ok(None),
            };
            style.text.overflow_wrap = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::Hyphens => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "manual" => (HyphensVal::Manual, "manual"),
                "none" => (HyphensVal::None, "none"),
                "auto" => (HyphensVal::Auto, "auto"),
                _ => return Ok(None),
            };
            style.text.hyphens = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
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
                "auto" => FontSmoothingVal::Auto,
                "subpixel-antialiased" => FontSmoothingVal::SubpixelAntialiased,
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
            let Some((px, txt)) = eval_border_width_opt_text(value, calc_ctx, need_text) else {
                return Ok(None);
            };
            style.paint.outline_width = px;
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::OutlineStyle => {
            let Some((st, txt)) = eval_border_style_opt_text(value, true) else {
                return Ok(None);
            };
            style.paint.outline_style = st;
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::OutlineOffset => {
            let Some(px) = eval_length_px(value, calc_ctx) else {
                return Ok(None);
            };
            style.paint.outline_offset = FixedPx::from_f64_px(px);
            AppliedOutcome {
                color: None,
                css_text: if need_text {
                    format_css_px(px)
                } else {
                    String::new()
                },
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
                css_text: if need_text {
                    format_css_number(clamped)
                } else {
                    String::new()
                },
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
                set_eff_opt(style, ops, |e, x| e.backdrop_filter_ops = x);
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
            let flags = super::containment_types::parse_will_change_flags(value);
            set_eff_str(style, &txt, "auto", |e, x| e.will_change = x);
            set_eff_val(style, flags, |e, x| e.will_change_flags = x);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransitionDuration
        | P::TransitionDelay
        | P::TransitionProperty
        | P::TransitionBehavior
        | P::TransitionTimingFunction
        | P::AnimationDuration
        | P::AnimationDelay
        | P::AnimationTimingFunction
        | P::AnimationName
        | P::AnimationIterationCount
        | P::AnimationDirection
        | P::AnimationFillMode
        | P::AnimationPlayState => {
            let Some(Some(txt)) =
                super::motion_ir::apply_motion_longhand(prop, value, style, calc_ctx, env)
            else {
                return Ok(None);
            };
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Interaction / Scroll / Lists / Content / Forced Colors ---
        P::Cursor => {
            let Some((cursor, txt)) = eval_cursor_value(value, calc_ctx, color_ctx, need_text)
            else {
                return Ok(None);
            };
            style.props.cursor = cursor;
            AppliedOutcome {
                color: None,
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::PointerEvents => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "none" => (PointerEventsVal::None, "none"),
                "auto" => (PointerEventsVal::Auto, "auto"),
                "visiblepainted" => (PointerEventsVal::Auto, "visiblepainted"),
                "visiblefill" => (PointerEventsVal::Auto, "visiblefill"),
                "visiblestroke" => (PointerEventsVal::Auto, "visiblestroke"),
                "visible" => (PointerEventsVal::Auto, "visible"),
                "painted" => (PointerEventsVal::Auto, "painted"),
                "fill" => (PointerEventsVal::Auto, "fill"),
                "stroke" => (PointerEventsVal::Auto, "stroke"),
                "all" => (PointerEventsVal::Auto, "all"),
                "bounding-box" => (PointerEventsVal::Auto, "bounding-box"),
                _ => return Ok(None),
            };
            style.props.pointer_events = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::UserSelect | P::WebkitUserSelect => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "auto" => (UserSelectVal::Auto, "auto"),
                "none" => (UserSelectVal::None, "none"),
                "text" => (UserSelectVal::Text, "text"),
                "all" => (UserSelectVal::All, "all"),
                _ => return Ok(None),
            };
            style.props.user_select = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::Resize => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "none" => (ResizeVal::None, "none"),
                "both" => (ResizeVal::Both, "both"),
                "horizontal" => (ResizeVal::Horizontal, "horizontal"),
                "inline" => (ResizeVal::Horizontal, "inline"),
                "vertical" => (ResizeVal::Vertical, "vertical"),
                "block" => (ResizeVal::Vertical, "block"),
                _ => return Ok(None),
            };
            style.props.resize = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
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
                css_text: if need_text {
                    format_css_px(px)
                } else {
                    String::new()
                },
            }
        }
        P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft => {
            let Some((v, txt)) = eval_lp_or_auto_opt_text(value, calc_ctx, true, need_text) else {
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
                css_text: opt_cow_text(txt, need_text),
            }
        }
        P::ScrollSnapType => {
            let Some(v) = parse_scroll_snap_type(value) else {
                return Ok(None);
            };
            style.props.scroll_snap_type = v;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(v.as_css_str(), need_text),
            }
        }
        P::ScrollSnapAlign => {
            let Some(v) = parse_scroll_snap_align(value) else {
                return Ok(None);
            };
            style.props.scroll_snap_align = v;
            AppliedOutcome {
                color: None,
                css_text: if need_text {
                    v.to_css_string()
                } else {
                    String::new()
                },
            }
        }
        P::ScrollSnapStop => {
            let Some(v) = parse_scroll_snap_stop(value) else {
                return Ok(None);
            };
            style.props.scroll_snap_stop = v;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(v.as_css_str(), need_text),
            }
        }
        P::ScrollBehavior => {
            let Some(v) = parse_scroll_behavior(value) else {
                return Ok(None);
            };
            style.props.scroll_behavior = v;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(v.as_css_str(), need_text),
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
                            zenui_css_value_parse::at_rule::escape_css_ident(&s)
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
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "auto" => (ForcedColorAdjust::Auto, "auto"),
                "none" => (ForcedColorAdjust::None, "none"),
                "preserve-parent-color" => (
                    ForcedColorAdjust::PreserveParentColor,
                    "preserve-parent-color",
                ),
                _ => return Ok(None),
            };
            style.props.forced_color_adjust = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::ColorScheme => {
            let Some(scheme_val) = eval_color_scheme(value) else {
                return Ok(None);
            };
            let txt = if need_text {
                scheme_val.as_deref().unwrap_or("normal").to_owned()
            } else {
                String::new()
            };
            style.props.color_scheme = scheme_val;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ScrollbarColor => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.props.scrollbar_color = None;
                AppliedOutcome {
                    color: None,
                    css_text: opt_static_text("auto", need_text),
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
                    css_text: if need_text {
                        format!("{} {}", thumb.to_css_string(), track.to_css_string())
                    } else {
                        String::new()
                    },
                }
            } else {
                return Ok(None);
            }
        }
        P::ScrollbarWidth => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "auto" => (ScrollbarWidthVal::Auto, "auto"),
                "thin" => (ScrollbarWidthVal::Thin, "thin"),
                "none" => (ScrollbarWidthVal::None, "none"),
                _ => return Ok(None),
            };
            style.props.scrollbar_width = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
            }
        }
        P::ObjectFit => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = ascii_lower_cow(s);
            let (val, canon) = match lower.as_ref() {
                "fill" => (ObjectFitVal::Fill, "fill"),
                "contain" => (ObjectFitVal::Contain, "contain"),
                "cover" => (ObjectFitVal::Cover, "cover"),
                "none" => (ObjectFitVal::None, "none"),
                "scale-down" => (ObjectFitVal::ScaleDown, "scale-down"),
                _ => return Ok(None),
            };
            style.paint.object_fit = val;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(canon, need_text),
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
                    names.push(zenui_css_value_parse::at_rule::escape_css_ident(&name));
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
        P::MaskImage
        | P::MaskMode
        | P::MaskComposite
        | P::MaskOrigin
        | P::MaskClip
        | P::MaskRepeat
        | P::MaskSize
        | P::MaskPosition => {
            let allow_url =
                env.capability.profile() != super::capability::CapabilityProfile::Current;
            let Some(txt) = super::computed_mask::apply_mask_layer_prop(
                prop,
                value,
                style,
                calc_ctx,
                color_ctx,
                allow_url,
                current_color_template,
            ) else {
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
            let Some(flags) = super::containment_types::parse_contain_flags(value) else {
                return Ok(None);
            };
            style.props.contain = flags;
            AppliedOutcome {
                color: None,
                css_text: if need_text {
                    flags.as_css_string()
                } else {
                    String::new()
                },
            }
        }
        P::ScrollbarGutter => {
            let Some(v) = parse_scrollbar_gutter(value) else {
                return Ok(None);
            };
            style.props.scrollbar_gutter = v;
            AppliedOutcome {
                color: None,
                css_text: opt_static_text(v.as_css_str(), need_text),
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
        | P::MaskType
        | P::TableLayout
        | P::TransformStyle => {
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
