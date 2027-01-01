//! `@media` 与 `@supports` 条件求值（拆离自 `matcher_conditions.rs` 以控制单文件体积）。
//!
//! - `@media` 严格采用 Kleene 三值逻辑（[`TriBool`]），支持 MQ4 范围/传统语法的 `width`、`height`、
//!   `aspect-ratio`、`resolution`、`color`、`monochrome`、`color-index`、`-webkit-device-pixel-ratio`
//!   及离散值特性（`color-gamut`、`dynamic-range`、`update`、`scripting`、`overflow-*`、`grid`、
//!   `prefers-reduced-transparency`、`display-mode`）；
//! - `FULL_CASCADE @supports` 与预级联过滤共用 [`is_valid_full_cascade_decl`]，并支持 CSS Conditional 5
//!   `font-tech(...)` / `font-format(...)`。

#[cfg(feature = "runtime-css")]
use zenui_css_ir::at_rule::SupportsCondition;
use zenui_css_ir::at_rule::{MediaCondition, MediaFeature, MediaQuery, MediaQueryList, MediaType};
#[cfg(feature = "runtime-css")]
use zenui_css_ir::lexer::escape_css_ident;
use zenui_css_ir::value::{CssValue, Unit};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::parser::{
    parse_inline_style_full_cascade, parse_inline_style_full_cascade_strict,
};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::value::validate_declaration_value_str;

use super::calc_eval::{CalcContext, css_saturate_i32, eval_css_qty, eval_length_px};
#[cfg(feature = "runtime-css")]
use super::capability::{CapabilityMatrix, CapabilityProfile};
#[cfg(feature = "runtime-css")]
use super::decl_validate::is_valid_full_cascade_decl;
use super::facts::Environment;
use super::matcher_conditions::{
    TriBool, compare_aspect_ratio, compare_range, eval_aspect_ratio_value,
};
#[cfg(feature = "runtime-css")]
use super::property::{MAX_INTERNED_NAME_BYTES, PropertyId, StandardProperty};
use super::types::{
    CascadeMediaType, ColorSchemePref, ContrastPref, ForcedColorsPref, HoverPref, PointerPref,
    ReducedMotionPref,
};
#[cfg(feature = "runtime-css")]
use super::value::check_decl_deterministic_intern_limits;

/// 在给定能力矩阵下求值 `@supports` 条件。
#[cfg(feature = "runtime-css")]
pub(crate) fn eval_supports_condition(cond: &SupportsCondition, matrix: CapabilityMatrix) -> bool {
    if matrix.profile() == CapabilityProfile::Current {
        return matrix.evaluate_supports(cond);
    }
    cond.evaluate_with_fonts(
        &full_cascade_supports_decl,
        &|sel| {
            zenui_css_parse::selector::parse_complex_selector_unforgiving(
                sel,
                zenui_css_value_parse::selector::SelectorProfile::FullCascade,
            )
            .is_ok()
        },
        &full_cascade_supports_font_tech,
        &full_cascade_supports_font_format,
    )
}

/// 按 CSS Conditional Rules Level 3 校验引擎对单条声明的真实支持：
/// 自定义属性按 `<declaration-value>` 递归校验平衡分隔符及 `var()`/`attr()`；
/// 标准属性仅对本引擎 `StandardProperty` 中已实现且能被接受的声明返回 `true`，
/// 未实现属性（如 `view-transition-name`）与预级联丢弃行为严格一致地返回 `false`。
#[cfg(feature = "runtime-css")]
fn full_cascade_supports_decl(property: &str, value: &str) -> bool {
    // `property` 已由 `at_rule_supports` 解码为标识符文本（如 `--\ ` → `"-- "`），绝不可再做 `.trim_ascii()`。
    if property.is_empty() || property.len() > MAX_INTERNED_NAME_BYTES {
        return false;
    }
    let val_trimmed = zenui_css_value_parse::lexer::trim_css_ascii_ws(value);
    // CSS Custom Properties 1: 自定义属性允许空值（如 `@supports (--x: )` / `@supports (--x:)`），
    // 统一通过 `validate_declaration_value_str` 校验分隔符平衡、尾部 `!important` 与 `var()`/`attr()` 语法，
    // 并同步执行与 `parse_css` 一致的确定性字节与编码键预算检查。
    if PropertyId::is_valid_custom_name(property) {
        if val_trimmed.len() > super::value::MAX_INTERNED_VALUE_BYTES.saturating_add(64)
            || validate_declaration_value_str(val_trimmed, true, true).is_err()
        {
            return false;
        }
        if val_trimmed.len() <= 512 {
            return true;
        }
        let decl_text = format!("{}:{val_trimmed}", escape_css_ident(property));
        let Ok(parsed) = parse_inline_style_full_cascade_strict(&decl_text) else {
            return false;
        };
        let [decl] = parsed.as_slice() else {
            return false;
        };
        return check_decl_deterministic_intern_limits(
            &decl.property,
            None,
            &decl.value,
            &decl.raw_value,
        )
        .is_ok();
    }
    if val_trimmed.is_empty() || zenui_css_value_parse::lexer::has_top_level_semicolon(val_trimmed)
    {
        return false;
    }
    let lower = property.to_ascii_lowercase();
    let Some(std_prop) = StandardProperty::from_css_name(&lower) else {
        return false;
    };
    let decl_text = format!("{property}: {val_trimmed}");
    let Ok(parsed) = parse_inline_style_full_cascade(&decl_text) else {
        return false;
    };
    let [decl] = parsed.as_slice() else {
        return false;
    };
    is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
        && check_decl_deterministic_intern_limits(
            &decl.property,
            Some(std_prop),
            &decl.value,
            &decl.raw_value,
        )
        .is_ok()
}

/// CSS Conditional Rules 5 `font-tech(<font-tech>)` 静态支持表（对齐 Chrome 158 基线）。
#[cfg(feature = "runtime-css")]
fn full_cascade_supports_font_tech(tech: &str) -> bool {
    matches!(
        tech,
        "features-opentype"
            | "features-aat"
            | "color-colrv0"
            | "color-colrv1"
            | "color-sbix"
            | "color-cbdt"
            | "variations"
            | "palettes"
    )
}

/// CSS Conditional Rules 5 `font-format(<font-format>)` 静态支持表（对齐 Chrome 158 基线）。
#[cfg(feature = "runtime-css")]
fn full_cascade_supports_font_format(fmt: &str) -> bool {
    matches!(
        fmt,
        "woff" | "woff2" | "truetype" | "opentype" | "collection"
    )
}

pub(super) fn eval_media_query_list(list: &MediaQueryList, env: &Environment) -> bool {
    if list.queries.is_empty() {
        return true;
    }
    list.queries
        .iter()
        .any(|q| eval_media_query(q, env).is_true())
}

fn eval_media_query(query: &MediaQuery, env: &Environment) -> TriBool {
    let type_match = match query.media_type {
        None | Some(MediaType::All) => TriBool::True,
        Some(MediaType::Screen) => TriBool::from_bool(env.media_type == CascadeMediaType::Screen),
        Some(MediaType::Print) => TriBool::from_bool(env.media_type == CascadeMediaType::Print),
        Some(MediaType::Other) => TriBool::False,
    };
    let cond_match = match &query.condition {
        Some(cond) => eval_media_condition(cond, env),
        None => TriBool::True,
    };
    let combined = type_match.and(cond_match);
    if query.negated {
        combined.not()
    } else {
        combined
    }
}

fn eval_media_condition(cond: &MediaCondition, env: &Environment) -> TriBool {
    enum Frame<'a> {
        Eval(&'a MediaCondition),
        Not,
        And(usize),
        Or(usize),
    }
    let mut frames = vec![Frame::Eval(cond)];
    let mut vals: Vec<TriBool> = Vec::new();
    while let Some(frame) = frames.pop() {
        match frame {
            Frame::Eval(node) => match node {
                MediaCondition::Feature(feat) => vals.push(eval_media_feature(feat, env)),
                MediaCondition::GeneralEnclosed => vals.push(TriBool::Unknown),
                MediaCondition::Not(inner) => {
                    frames.push(Frame::Not);
                    frames.push(Frame::Eval(inner));
                }
                MediaCondition::And(items) => {
                    frames.push(Frame::And(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
                MediaCondition::Or(items) => {
                    frames.push(Frame::Or(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
            },
            Frame::Not => {
                if let Some(v) = vals.last_mut() {
                    *v = v.not();
                }
            }
            Frame::And(len) => {
                let start = vals.len().saturating_sub(len);
                let mut acc = TriBool::True;
                for v in vals.drain(start..) {
                    acc = acc.and(v);
                }
                vals.push(acc);
            }
            Frame::Or(len) => {
                let start = vals.len().saturating_sub(len);
                let mut acc = TriBool::False;
                for v in vals.drain(start..) {
                    acc = acc.or(v);
                }
                vals.push(acc);
            }
        }
    }
    vals.pop().unwrap_or(TriBool::Unknown)
}

fn media_calc_ctx(env: &Environment) -> CalcContext {
    let base_rem = env.initial_root_font_size.to_f64_px();
    let vw = env.viewport_width.to_f64_px();
    let vh = env.viewport_height.to_f64_px();
    CalcContext {
        root_font_size_px: base_rem,
        elem_font_size_px: base_rem,
        root_line_height_px: base_rem * 1.2,
        elem_line_height_px: base_rem * 1.2,
        viewport_width_px: vw,
        viewport_height_px: vh,
        container_width_px: Some(vw),
        container_height_px: Some(vh),
        cq_w_is_viewport_fallback: true,
        cq_h_is_viewport_fallback: true,
        track_viewport_use: true,
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    }
}

/// `@media` 查询中的长度换算：`rem`/`em` 均按未乘 `text_scale` 的初始根字号计算（ADR-0075），
/// `cqw`..`cqmax` 按小视口宽高解析，直接复用 `calc_eval::eval_length_px`。
pub(super) fn eval_query_length_px(value: &CssValue, env: &Environment) -> Option<f64> {
    let ctx = media_calc_ctx(env);
    eval_length_px(value, &ctx).map(|px| if px.is_nan() { 0.0 } else { px })
}

/// 求值 `@media` 分辨率值（`dppx` / `x` / `dpi` / `dpcm` 或 `calc(...)`）：
/// 拒绝无单位 `0`、负字面量与 `infinite` 关键字（返回 `None` → `Unknown`）；
/// `calc()` 负值或 `NaN` 钳制为 `0dppx`，`+inf` 保留以支持 `(resolution < calc(1dppx / 0))`。
pub(super) fn eval_media_resolution_dppx(value: &CssValue, env: &Environment) -> Option<f64> {
    match value {
        CssValue::Dimension { value: n, unit } => {
            if !n.is_finite() || *n < 0.0 {
                return None;
            }
            let Unit::Other(u) = unit else {
                return None;
            };
            if u.eq_ignore_ascii_case("dppx") || u.eq_ignore_ascii_case("x") {
                Some(*n)
            } else if u.eq_ignore_ascii_case("dpi") {
                Some(*n / 96.0)
            } else if u.eq_ignore_ascii_case("dpcm") {
                Some(*n * (2.54 / 96.0))
            } else {
                None
            }
        }
        CssValue::Calc(_) => {
            let dppx = eval_css_qty(value, &media_calc_ctx(env))?.to_dppx()?;
            if dppx.is_nan() || dppx < 0.0 {
                Some(0.0)
            } else {
                Some(dppx)
            }
        }
        _ => None,
    }
}

fn eval_media_integer(value: &CssValue, env: &Environment) -> Option<i32> {
    match value {
        CssValue::Number(n) => Some(css_saturate_i32(*n)),
        CssValue::Calc(_) => {
            let n = eval_css_qty(value, &media_calc_ctx(env))?.to_number()?;
            Some(css_saturate_i32(n))
        }
        _ => None,
    }
}

pub(super) fn eval_media_number(value: &CssValue, env: &Environment) -> Option<f64> {
    match value {
        CssValue::Number(n) => n.is_finite().then_some(*n),
        CssValue::Calc(_) => {
            let n = eval_css_qty(value, &media_calc_ctx(env))?.to_number()?;
            Some(if n.is_nan() { 0.0 } else { n })
        }
        _ => None,
    }
}

fn eval_media_feature(feat: &MediaFeature, env: &Environment) -> TriBool {
    match feat {
        MediaFeature::Width { op, value } => {
            let Some(rhs) = eval_query_length_px(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(env.viewport_width.to_f64_px(), *op, rhs))
        }
        MediaFeature::Height { op, value } => {
            let Some(rhs) = eval_query_length_px(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(env.viewport_height.to_f64_px(), *op, rhs))
        }
        MediaFeature::AspectRatio { op, value } => {
            let base_rem = env.initial_root_font_size.to_f64_px();
            let vw = env.viewport_width.to_f64_px();
            let vh = env.viewport_height.to_f64_px();
            let Some((num, den)) = eval_aspect_ratio_value(
                value,
                (base_rem, base_rem * 1.2),
                (base_rem, base_rem * 1.2),
                (vw, vh),
                (true, true),
                env,
            ) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_aspect_ratio(vw, vh, *op, num, den))
        }
        MediaFeature::Resolution { op, value } => {
            let Some(rhs) = eval_media_resolution_dppx(value, env) else {
                return TriBool::Unknown;
            };
            // 对齐 Blink `f32` 精度比较，使 `37.7952755906dpcm` 与 `1dppx` 精确相等。
            let lhs = f64::from(env.device_pixel_ratio.to_f64() as f32);
            let rhs_f32 = f64::from(rhs as f32);
            TriBool::from_bool(compare_range(lhs, *op, rhs_f32))
        }
        MediaFeature::Color { op, value } => {
            let Some(rhs) = eval_media_integer(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(8.0, *op, f64::from(rhs)))
        }
        MediaFeature::Monochrome { op, value } => {
            let Some(rhs) = eval_media_integer(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(0.0, *op, f64::from(rhs)))
        }
        MediaFeature::ColorIndex { op, value } => {
            let Some(rhs) = eval_media_integer(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(0.0, *op, f64::from(rhs)))
        }
        MediaFeature::DevicePixelRatio { op, value } => {
            let Some(rhs) = eval_media_number(value, env) else {
                return TriBool::Unknown;
            };
            let lhs = f64::from(env.device_pixel_ratio.to_f64() as f32);
            let rhs_f32 = f64::from(rhs as f32);
            TriBool::from_bool(compare_range(lhs, *op, rhs_f32))
        }
        MediaFeature::Orientation(val) => {
            let is_portrait = env.viewport_height >= env.viewport_width;
            match val.to_ascii_lowercase().as_str() {
                "portrait" => TriBool::from_bool(is_portrait),
                "landscape" => TriBool::from_bool(!is_portrait),
                _ => TriBool::Unknown,
            }
        }
        MediaFeature::PrefersColorScheme(val) => match val.to_ascii_lowercase().as_str() {
            "light" => TriBool::from_bool(env.color_scheme == ColorSchemePref::Light),
            "dark" => TriBool::from_bool(env.color_scheme == ColorSchemePref::Dark),
            _ => TriBool::Unknown,
        },
        MediaFeature::PrefersReducedMotion(val) => match val.to_ascii_lowercase().as_str() {
            "no-preference" => {
                TriBool::from_bool(env.reduced_motion == ReducedMotionPref::NoPreference)
            }
            "reduce" => TriBool::from_bool(env.reduced_motion == ReducedMotionPref::Reduce),
            _ => TriBool::Unknown,
        },
        MediaFeature::PrefersContrast(val) => match val.to_ascii_lowercase().as_str() {
            "no-preference" => TriBool::from_bool(env.contrast == ContrastPref::NoPreference),
            "more" => TriBool::from_bool(env.contrast == ContrastPref::More),
            "less" => TriBool::from_bool(env.contrast == ContrastPref::Less),
            "custom" => TriBool::from_bool(env.contrast == ContrastPref::Custom),
            _ => TriBool::Unknown,
        },
        MediaFeature::ForcedColors(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.forced_colors == ForcedColorsPref::None),
            "active" => TriBool::from_bool(env.forced_colors == ForcedColorsPref::Active),
            _ => TriBool::Unknown,
        },
        MediaFeature::Pointer(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.pointer == PointerPref::None),
            "coarse" => TriBool::from_bool(env.pointer == PointerPref::Coarse),
            "fine" => TriBool::from_bool(env.pointer == PointerPref::Fine),
            _ => TriBool::Unknown,
        },
        MediaFeature::AnyPointer(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.any_pointer == PointerPref::None),
            "coarse" => TriBool::from_bool(env.any_pointer == PointerPref::Coarse),
            "fine" => TriBool::from_bool(env.any_pointer == PointerPref::Fine),
            _ => TriBool::Unknown,
        },
        MediaFeature::Hover(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.hover == HoverPref::None),
            "hover" => TriBool::from_bool(env.hover == HoverPref::Hover),
            _ => TriBool::Unknown,
        },
        MediaFeature::AnyHover(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.any_hover == HoverPref::None),
            "hover" => TriBool::from_bool(env.any_hover == HoverPref::Hover),
            _ => TriBool::Unknown,
        },
        MediaFeature::Other { name, value: None } => match name.as_str() {
            "hover" => TriBool::from_bool(env.hover != HoverPref::None),
            "any-hover" => TriBool::from_bool(env.any_hover != HoverPref::None),
            "pointer" => TriBool::from_bool(env.pointer != PointerPref::None),
            "any-pointer" => TriBool::from_bool(env.any_pointer != PointerPref::None),
            "forced-colors" => TriBool::from_bool(env.forced_colors != ForcedColorsPref::None),
            "prefers-reduced-motion" => {
                TriBool::from_bool(env.reduced_motion != ReducedMotionPref::NoPreference)
            }
            "prefers-contrast" => TriBool::from_bool(env.contrast != ContrastPref::NoPreference),
            "prefers-color-scheme"
            | "orientation"
            | "aspect-ratio"
            | "color"
            | "color-gamut"
            | "dynamic-range"
            | "scripting"
            | "overflow-block"
            | "display-mode"
            | "device-posture" => TriBool::True,
            "width" => TriBool::from_bool(env.viewport_width.to_f64_px() > 0.0),
            "height" => TriBool::from_bool(env.viewport_height.to_f64_px() > 0.0),
            "resolution" | "-webkit-device-pixel-ratio" => {
                TriBool::from_bool(env.device_pixel_ratio.to_f64() > 0.0)
            }
            "monochrome" | "grid" | "color-index" | "prefers-reduced-transparency" | "scan" => {
                TriBool::False
            }
            "update" | "overflow-inline" => {
                TriBool::from_bool(env.media_type != CascadeMediaType::Print)
            }
            _ => TriBool::Unknown,
        },
        MediaFeature::Other {
            name,
            value: Some(val),
        } => eval_other_valued_media_feature(name, val, env),
    }
}

fn eval_other_valued_media_feature(name: &str, val: &CssValue, env: &Environment) -> TriBool {
    if name == "grid" {
        return match eval_media_integer(val, env) {
            Some(0) => TriBool::True,
            Some(1) => TriBool::False,
            _ => TriBool::Unknown,
        };
    }
    let CssValue::Ident(raw) = val else {
        return TriBool::Unknown;
    };
    let lower = raw.to_ascii_lowercase();
    let is_print = env.media_type == CascadeMediaType::Print;
    match name {
        "color-gamut" => match lower.as_str() {
            "srgb" => TriBool::True,
            "p3" | "rec2020" => TriBool::False,
            _ => TriBool::Unknown,
        },
        "dynamic-range" => match lower.as_str() {
            "standard" => TriBool::True,
            "high" => TriBool::False,
            _ => TriBool::Unknown,
        },
        "update" => match lower.as_str() {
            "fast" => TriBool::from_bool(!is_print),
            "slow" => TriBool::False,
            "none" => TriBool::from_bool(is_print),
            _ => TriBool::Unknown,
        },
        "scripting" => match lower.as_str() {
            "enabled" => TriBool::True,
            "initial-only" | "none" => TriBool::False,
            _ => TriBool::Unknown,
        },
        "overflow-block" => match lower.as_str() {
            "scroll" => TriBool::from_bool(!is_print),
            "paged" => TriBool::from_bool(is_print),
            "none" => TriBool::False,
            _ => TriBool::Unknown,
        },
        "overflow-inline" => match lower.as_str() {
            "scroll" => TriBool::from_bool(!is_print),
            "none" => TriBool::from_bool(is_print),
            _ => TriBool::Unknown,
        },
        "prefers-reduced-transparency" => match lower.as_str() {
            "no-preference" => TriBool::True,
            "reduce" => TriBool::False,
            _ => TriBool::Unknown,
        },
        "display-mode" => match lower.as_str() {
            "browser" => TriBool::True,
            "fullscreen"
            | "standalone"
            | "minimal-ui"
            | "window-controls-overlay"
            | "picture-in-picture"
            | "tabbed" => TriBool::False,
            _ => TriBool::Unknown,
        },
        "scan" => match lower.as_str() {
            "progressive" | "interlace" => TriBool::False,
            _ => TriBool::Unknown,
        },
        "device-posture" => match lower.as_str() {
            "continuous" => TriBool::True,
            "folded" => TriBool::False,
            _ => TriBool::Unknown,
        },
        _ => TriBool::Unknown,
    }
}
