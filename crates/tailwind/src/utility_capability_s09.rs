//! S09 Tailwind 内部 `--tw-mask-*` 组合槽（40 项工具及 3 项渐变停点槽位）的闭默认能力校验。

use zenui_css::value::{CssValue, parse_value};
use zenui_style::cascade::{CapabilityError, CapabilityMatrix, CapabilityStatus};

use crate::ecma::trim_js;
use crate::utility_capability_slots::{
    check_single_axis_tw_value, check_tw_slot_as_property, value_has_top_level_semicolon,
    walk_css_value_exhaustive,
};

fn reject_mask_slot(
    tw_prop: &str,
    val: &str,
    reason: &'static str,
    suggestion: &'static str,
) -> CapabilityError {
    CapabilityError::new(
        format!("{tw_prop}: {val}"),
        CapabilityStatus::Unsupported { reason, suggestion },
    )
}

fn check_no_top_level_semi(tw_prop: &str, val: &str) -> Result<(), CapabilityError> {
    if value_has_top_level_semicolon(val) {
        return Err(reject_mask_slot(
            tw_prop,
            val,
            "Tailwind internal slot value cannot contain a top-level `;`",
            "provide a valid CSS mask value without embedded `;`",
        ));
    }
    Ok(())
}

fn check_mask_image_expr(
    tw_prop: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    check_no_top_level_semi(tw_prop, val)?;
    let trimmed = trim_js(val);
    if trimmed.eq_ignore_ascii_case("initial") {
        return Ok(());
    }
    check_tw_slot_as_property(tw_prop, "mask-image", trimmed, matrix)?;
    let reject = || {
        reject_mask_slot(
            tw_prop,
            val,
            "malformed or unsupported image expression in Tailwind mask slot",
            "use a CSS gradient function or `var(...)` expression (without `url()`, `image-set()`, or `cross-fade()`)",
        )
    };
    let parsed = parse_value(trimmed).map_err(|_| reject())?;
    walk_css_value_exhaustive(
        &parsed,
        &mut |node| match node {
            CssValue::RawTokens(_) => Err(reject()),
            CssValue::Function { name, .. }
                if matches!(
                    name.to_ascii_lowercase().as_str(),
                    "url" | "image-set" | "-webkit-image-set" | "cross-fade" | "element" | "paint"
                ) =>
            {
                Err(reject())
            }
            _ => Ok(()),
        },
        &mut |_, _| Ok(()),
    )
}

fn check_mask_probe(
    tw_prop: &str,
    val: &str,
    probe: impl FnOnce(&str) -> String,
    reason: &'static str,
    suggestion: &'static str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    check_no_top_level_semi(tw_prop, val)?;
    let trimmed = trim_js(val);
    if trimmed.is_empty() {
        return Err(reject_mask_slot(tw_prop, val, reason, suggestion));
    }
    if trimmed.eq_ignore_ascii_case("initial") {
        return Ok(());
    }
    let parsed =
        parse_value(trimmed).map_err(|_| reject_mask_slot(tw_prop, val, reason, suggestion))?;
    if matches!(parsed, CssValue::Var { .. } | CssValue::Wide(_)) {
        return Ok(());
    }
    walk_css_value_exhaustive(
        &parsed,
        &mut |node| {
            if matches!(node, CssValue::RawTokens(_)) {
                return Err(reject_mask_slot(tw_prop, val, reason, suggestion));
            }
            Ok(())
        },
        &mut |_, _| Ok(()),
    )?;
    let candidate = probe(trimmed);
    matrix
        .check_declaration_css("mask-image", &candidate)
        .map_err(|_| reject_mask_slot(tw_prop, val, reason, suggestion))
}

/// 校验全部 40 个 `--tw-mask-*` 组合槽（以及 `--tw-mask-*-stops` 辅助槽）；非 mask 槽返回 `Ok(false)`。
pub(crate) fn check_tw_mask_slot(
    property: &str,
    val: &str,
    matrix: CapabilityMatrix,
) -> Result<bool, CapabilityError> {
    match property {
        "--tw-mask-linear" | "--tw-mask-radial" | "--tw-mask-conic" | "--tw-mask-left"
        | "--tw-mask-right" | "--tw-mask-bottom" | "--tw-mask-top" => {
            check_mask_image_expr(property, val, matrix)?;
            Ok(true)
        }
        "--tw-mask-linear-from-color"
        | "--tw-mask-linear-to-color"
        | "--tw-mask-radial-from-color"
        | "--tw-mask-radial-to-color"
        | "--tw-mask-conic-from-color"
        | "--tw-mask-conic-to-color"
        | "--tw-mask-top-from-color"
        | "--tw-mask-top-to-color"
        | "--tw-mask-right-from-color"
        | "--tw-mask-right-to-color"
        | "--tw-mask-bottom-from-color"
        | "--tw-mask-bottom-to-color"
        | "--tw-mask-left-from-color"
        | "--tw-mask-left-to-color" => {
            check_tw_slot_as_property(property, "color", val, matrix)?;
            Ok(true)
        }
        "--tw-mask-linear-from-position"
        | "--tw-mask-linear-to-position"
        | "--tw-mask-radial-from-position"
        | "--tw-mask-radial-to-position"
        | "--tw-mask-top-from-position"
        | "--tw-mask-top-to-position"
        | "--tw-mask-right-from-position"
        | "--tw-mask-right-to-position"
        | "--tw-mask-bottom-from-position"
        | "--tw-mask-bottom-to-position"
        | "--tw-mask-left-from-position"
        | "--tw-mask-left-to-position" => {
            check_single_axis_tw_value(property, "translate", val, matrix)?;
            Ok(true)
        }
        "--tw-mask-conic-from-position" | "--tw-mask-conic-to-position" => {
            check_mask_probe(
                property,
                val,
                |e| format!("conic-gradient(black {e}, transparent)"),
                "invalid stop position in Tailwind conic mask slot",
                "use a CSS angle or percentage such as `45deg` or `50%`",
                matrix,
            )?;
            Ok(true)
        }
        "--tw-mask-linear-position" => {
            check_mask_probe(
                property,
                val,
                |e| format!("linear-gradient({e}, black, transparent)"),
                "invalid direction or angle in Tailwind linear mask slot",
                "use a CSS angle (e.g. `45deg`) or side/corner (`to bottom right`)",
                matrix,
            )?;
            Ok(true)
        }
        "--tw-mask-conic-position" => {
            check_mask_probe(
                property,
                val,
                |e| format!("conic-gradient(from {e}, black, transparent)"),
                "invalid start angle in Tailwind conic mask slot",
                "use a CSS angle such as `45deg` or `0.25turn`",
                matrix,
            )?;
            Ok(true)
        }
        "--tw-mask-radial-shape" => {
            check_no_top_level_semi(property, val)?;
            let trimmed = trim_js(val);
            let parsed = parse_value(trimmed).map_err(|_| {
                reject_mask_slot(
                    property,
                    val,
                    "invalid radial mask shape",
                    "use `circle` or `ellipse`",
                )
            })?;
            let ok = matches!(parsed, CssValue::Wide(_) | CssValue::Var { .. })
                || matches!(
                    &parsed,
                    CssValue::Ident(kw)
                        if kw.eq_ignore_ascii_case("circle") || kw.eq_ignore_ascii_case("ellipse")
                );
            if ok {
                Ok(true)
            } else {
                Err(reject_mask_slot(
                    property,
                    val,
                    "`--tw-mask-radial-shape` only accepts `circle` or `ellipse`",
                    "use `mask-circle` or `mask-ellipse`",
                ))
            }
        }
        "--tw-mask-radial-size" => {
            check_mask_probe(
                property,
                val,
                |e| format!("radial-gradient({e}, black, transparent)"),
                "invalid radial mask size",
                "use `closest-side`, `farthest-side`, `closest-corner`, `farthest-corner`, or explicit length/percentage radii",
                matrix,
            )?;
            Ok(true)
        }
        "--tw-mask-radial-position" => {
            check_tw_slot_as_property(property, "mask-position", val, matrix)?;
            Ok(true)
        }
        "--tw-mask-linear-stops" => {
            check_mask_probe(
                property,
                val,
                |e| format!("linear-gradient({e})"),
                "invalid stop list in Tailwind linear mask stops slot",
                "use valid CSS linear-gradient stops",
                matrix,
            )?;
            Ok(true)
        }
        "--tw-mask-radial-stops" => {
            check_mask_probe(
                property,
                val,
                |e| format!("radial-gradient({e})"),
                "invalid stop list in Tailwind radial mask stops slot",
                "use valid CSS radial-gradient stops",
                matrix,
            )?;
            Ok(true)
        }
        "--tw-mask-conic-stops" => {
            check_mask_probe(
                property,
                val,
                |e| format!("conic-gradient({e})"),
                "invalid stop list in Tailwind conic mask stops slot",
                "use valid CSS conic-gradient stops",
                matrix,
            )?;
            Ok(true)
        }
        _ => Ok(false),
    }
}
