//! 排版、变换、滤镜、动画与交互长手属性求值与 [`ComputedStyle`] 写入。

use std::sync::Arc;

use zenui_css::value::CssValue;

use super::calc_eval::{CalcContext, EvalQty, eval_css_qty, format_css_number, format_css_px};
use super::color_eval::ColorEvalCtx;
use super::computed::{
    BackgroundAttachmentVal, BackgroundBoxVal, BackgroundRepeatVal, BlendModeVal, ComputedStyle,
    CursorVal, FontSmoothingVal, FontStyleVal, HyphensVal, ImageRenderingVal, ListStylePositionVal,
    OverflowWrapVal, PointerEventsVal, ResizeVal, SpacingVal, TabSizeVal, TextAlignVal,
    TextDecorationStyleVal, TextOverflowVal, TextTransformVal, TextWrapModeVal, TextWrapStyleVal,
    UserSelectVal, WhiteSpaceCollapseVal, WordBreakVal,
};
use super::facts::{Environment, Facts, ResolveError};
use super::property::StandardProperty;
use super::resolve_apply::AppliedOutcome;
use super::resolve_apply_eval::{
    effects_mut, eval_background_image, eval_bg_position_axis, eval_border_style,
    eval_border_width, eval_box_shadow, eval_content_value, eval_filter_list, eval_font_size,
    eval_font_variant_numeric, eval_font_weight, eval_integer, eval_line_height, eval_lp,
    eval_lp_or_auto, eval_rotate, eval_scale, eval_scroll_snap_type, eval_text_decoration_line,
    eval_text_shadow, eval_time_seconds, eval_transform_origin, eval_transform_text,
    eval_translate, format_comma_ident_list, format_font_family, format_number_or_ident,
    format_timing_fn, format_value_with_lengths,
};
use super::shorthand::serialize_css_value_raw;
use super::types::{FixedFactor, FixedPx, FontFamilyId, ForcedColorAdjust};

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_typography_and_effects(
    prop: StandardProperty,
    value: &CssValue,
    style: &mut ComputedStyle,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    facts: &Facts,
    env: &Environment,
    parent_font_weight: u16,
) -> Result<Option<AppliedOutcome>, ResolveError> {
    use StandardProperty as P;
    let out = match prop {
        // --- Typography ---
        P::FontFamily => {
            let txt = format_font_family(value);
            if let Some(ref allowed) = env.registered_fonts {
                let first_family = txt
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');
                if !allowed.iter().any(|f| f.eq_ignore_ascii_case(first_family)) {
                    return Err(ResolveError::UnknownFontFamily {
                        family: first_family.to_owned(),
                    });
                }
            }
            let id = FontFamilyId::try_intern(&txt)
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
            let Some(w) = eval_font_weight(value, calc_ctx, parent_font_weight) else {
                return Ok(None);
            };
            style.text.font_weight = w;
            AppliedOutcome {
                color: None,
                css_text: w.to_string(),
            }
        }
        P::FontStyle => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.font_style = match lower.as_str() {
                "normal" => FontStyleVal::Normal,
                "italic" => FontStyleVal::Italic,
                "oblique" => FontStyleVal::Oblique,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::FontVariantNumeric => {
            let (flags, txt) = eval_font_variant_numeric(value);
            style.text.font_variant_numeric = flags;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::LineHeight => {
            let Some((lh, txt)) = eval_line_height(value, calc_ctx) else {
                return Ok(None);
            };
            style.text.line_height = lh;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::LetterSpacing | P::WordSpacing => {
            let (sp, txt) = if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal"))
            {
                (SpacingVal::Normal, "normal".to_owned())
            } else if let Some(px) = eval_css_qty(value, calc_ctx).and_then(EvalQty::to_px) {
                (SpacingVal::Px(FixedPx::from_f64_px(px)), format_css_px(px))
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
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::TextIndent => {
            let Some((lp, txt)) = eval_lp(value, calc_ctx, false) else {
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
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::TextOverflow => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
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
        P::TextDecorationThickness | P::TextUnderlineOffset => {
            let Some((v, txt)) = eval_lp_or_auto(value, calc_ctx, false) else {
                return Ok(None);
            };
            if prop == P::TextDecorationThickness {
                style.text.text_decoration_thickness = v;
            } else {
                style.text.text_underline_offset = v;
            }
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
        P::Hyphens | P::WebkitHyphens => {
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
        P::TabSize => match eval_css_qty(value, calc_ctx) {
            Some(EvalQty::Number(n)) if n >= 0.0 => {
                style.text.tab_size = TabSizeVal::Number(FixedFactor::from_f64(n));
                AppliedOutcome {
                    color: None,
                    css_text: format_css_number(n),
                }
            }
            Some(EvalQty::Px(px)) if px >= 0.0 => {
                style.text.tab_size = TabSizeVal::Px(FixedPx::from_f64_px(px));
                AppliedOutcome {
                    color: None,
                    css_text: format_css_px(px),
                }
            }
            _ => return Ok(None),
        },
        P::WebkitFontSmoothing => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.text.font_smoothing = match lower.as_str() {
                "auto" => FontSmoothingVal::Auto,
                "antialiased" => FontSmoothingVal::Antialiased,
                "none" => FontSmoothingVal::None,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::WebkitLineClamp => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
                style.text.line_clamp = 0;
                AppliedOutcome {
                    color: None,
                    css_text: "none".to_owned(),
                }
            } else if let Some(n) = eval_integer(value, calc_ctx)
                && n >= 0
            {
                style.text.line_clamp = n.min(i32::from(u16::MAX)) as u16;
                AppliedOutcome {
                    color: None,
                    css_text: n.to_string(),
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
            let Some((st, txt)) = eval_border_style(value) else {
                return Ok(None);
            };
            style.paint.outline_style = st;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::OutlineOffset => {
            let Some(px) = eval_css_qty(value, calc_ctx).and_then(EvalQty::to_px) else {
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
            if !val.is_finite() {
                return Ok(None);
            }
            let clamped = val.clamp(0.0, 1.0);
            style.paint.opacity = FixedFactor::from_f64(clamped);
            AppliedOutcome {
                color: None,
                css_text: format_css_number(clamped),
            }
        }
        P::BoxShadow => {
            let Some((layers, txt)) = eval_box_shadow(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            style.paint.box_shadow = layers;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TextShadow => {
            let Some((layers, txt)) = eval_text_shadow(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            style.paint.text_shadow = layers;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BackgroundImage => {
            let Some((img, txt)) = eval_background_image(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            style.paint.background_image = img;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BackgroundPositionX | P::BackgroundPositionY => {
            let Some((lp, txt)) = eval_bg_position_axis(value, calc_ctx) else {
                return Ok(None);
            };
            if prop == P::BackgroundPositionX {
                style.paint.background_position_x = lp;
            } else {
                style.paint.background_position_y = lp;
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BackgroundRepeat => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.paint.background_repeat = match lower.as_str() {
                "repeat" => BackgroundRepeatVal::Repeat,
                "no-repeat" => BackgroundRepeatVal::NoRepeat,
                "repeat-x" => BackgroundRepeatVal::RepeatX,
                "repeat-y" => BackgroundRepeatVal::RepeatY,
                "round" => BackgroundRepeatVal::Round,
                "space" => BackgroundRepeatVal::Space,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::BackgroundOrigin | P::BackgroundClip => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            let v = match lower.as_str() {
                "border-box" => BackgroundBoxVal::BorderBox,
                "padding-box" => BackgroundBoxVal::PaddingBox,
                "content-box" => BackgroundBoxVal::ContentBox,
                "text" if prop == P::BackgroundClip => BackgroundBoxVal::Text,
                _ => return Ok(None),
            };
            if prop == P::BackgroundOrigin {
                style.paint.background_origin = v;
            } else {
                style.paint.background_clip = v;
            }
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::BackgroundAttachment => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.paint.background_attachment = match lower.as_str() {
                "scroll" => BackgroundAttachmentVal::Scroll,
                "fixed" => BackgroundAttachmentVal::Fixed,
                "local" => BackgroundAttachmentVal::Local,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::BackgroundBlendMode | P::MixBlendMode => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            let v = match lower.as_str() {
                "normal" => BlendModeVal::Normal,
                "multiply" => BlendModeVal::Multiply,
                "screen" => BlendModeVal::Screen,
                "overlay" => BlendModeVal::Overlay,
                "darken" => BlendModeVal::Darken,
                "lighten" => BlendModeVal::Lighten,
                _ => return Ok(None),
            };
            if prop == P::BackgroundBlendMode {
                style.paint.background_blend_mode = v;
            } else {
                effects_mut(style).mix_blend_mode = v;
            }
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::BackgroundSize => {
            let txt = format_value_with_lengths(value, calc_ctx);
            style.paint.background_size = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Effects / Transforms / Filter / Motion ---
        P::Translate => {
            let Some((val, txt)) = eval_translate(value, calc_ctx) else {
                return Ok(None);
            };
            effects_mut(style).translate = val;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Scale => {
            let Some((val, txt)) = eval_scale(value, calc_ctx) else {
                return Ok(None);
            };
            effects_mut(style).scale = val;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Rotate => {
            let Some((val, txt)) = eval_rotate(value, calc_ctx) else {
                return Ok(None);
            };
            effects_mut(style).rotate = val;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Transform => {
            let txt = eval_transform_text(value, calc_ctx);
            effects_mut(style).transform = (txt != "none").then(|| Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransformOrigin => {
            let (origin, txt) = eval_transform_origin(value, calc_ctx);
            effects_mut(style).transform_origin = origin;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::Filter | P::BackdropFilter | P::WebkitBackdropFilter => {
            let Some(txt) = eval_filter_list(value, calc_ctx, color_ctx) else {
                return Ok(None);
            };
            let eff = effects_mut(style);
            let stored = (txt != "none").then(|| Arc::from(txt.as_str()));
            if prop == P::Filter {
                eff.filter = stored;
            } else {
                eff.backdrop_filter = stored;
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ClipPath => {
            let txt = format_value_with_lengths(value, calc_ctx);
            effects_mut(style).clip_path = (txt != "none").then(|| Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::WillChange => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            effects_mut(style).will_change = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransitionDuration | P::TransitionDelay | P::AnimationDuration | P::AnimationDelay => {
            let Some((ms, txt)) = eval_time_seconds(value, calc_ctx) else {
                return Ok(None);
            };
            let eff = effects_mut(style);
            match prop {
                P::TransitionDuration => eff.transition_duration = ms,
                P::TransitionDelay => eff.transition_delay = ms,
                P::AnimationDuration => eff.animation_duration = ms,
                P::AnimationDelay => eff.animation_delay = ms,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransitionProperty => {
            let txt = format_comma_ident_list(value);
            effects_mut(style).transition_property = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TransitionTimingFunction | P::AnimationTimingFunction => {
            let txt = format_timing_fn(value);
            let eff = effects_mut(style);
            if prop == P::TransitionTimingFunction {
                eff.transition_timing_function = Some(Arc::from(txt.as_str()));
            } else {
                eff.animation_timing_function = Some(Arc::from(txt.as_str()));
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationName => {
            let txt = serialize_css_value_raw(value);
            effects_mut(style).animation_name = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationIterationCount => {
            let txt = format_number_or_ident(value, calc_ctx);
            effects_mut(style).animation_iteration_count = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationDirection => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            effects_mut(style).animation_direction = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationFillMode => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            effects_mut(style).animation_fill_mode = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AnimationPlayState => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            effects_mut(style).animation_play_state = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Interaction / Scroll / Lists / Content / Forced Colors ---
        P::Cursor => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.cursor = match lower.as_str() {
                "auto" => CursorVal::Auto,
                "default" => CursorVal::Default,
                "pointer" => CursorVal::Pointer,
                "text" => CursorVal::Text,
                "not-allowed" => CursorVal::NotAllowed,
                "wait" => CursorVal::Wait,
                "move" => CursorVal::Move,
                "grab" => CursorVal::Grab,
                "grabbing" => CursorVal::Grabbing,
                "crosshair" => CursorVal::Crosshair,
                "help" => CursorVal::Help,
                "none" => CursorVal::None,
                _ => CursorVal::Auto,
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::PointerEvents => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.pointer_events = match lower.as_str() {
                "auto" => PointerEventsVal::Auto,
                "none" => PointerEventsVal::None,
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
                "horizontal" => ResizeVal::Horizontal,
                "vertical" => ResizeVal::Vertical,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ScrollMarginTop | P::ScrollMarginRight | P::ScrollMarginBottom | P::ScrollMarginLeft => {
            let Some(px) = eval_css_qty(value, calc_ctx).and_then(EvalQty::to_px) else {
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
            let txt = eval_scroll_snap_type(value);
            style.props.scroll_snap_type = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ScrollSnapAlign => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            style.props.scroll_snap_align = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::TouchAction => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            style.props.touch_action = Some(Arc::from(txt.as_str()));
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::ListStyleType => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            style.props.list_style_type = Some(Arc::from(txt.as_str()));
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
            let Some(txt) = eval_content_value(value, facts) else {
                return Ok(None);
            };
            style.props.content = Some(Arc::from(txt.as_str()));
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
        P::ImageRendering => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.props.image_rendering = match lower.as_str() {
                "auto" => ImageRenderingVal::Auto,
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
            let txt = format_number_or_ident(value, calc_ctx);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        _ => {
            let txt = format_value_with_lengths(value, calc_ctx);
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
    };
    Ok(Some(out))
}
