//! S04 能力矩阵的绘制组、层叠隔离、几何裁剪（`clip-path`）与交互策略（`pointer-events` / `user-select`）校验。
//!
//! 遵循 ADR-0086 闭默认（fail-closed）原则：SVG 专有关键字（`pointer-events: visiblePainted` 等、
//! `clip-path` 的 `url()` / `fill-box` / `stroke-box` / `view-box`）与 CSS Shapes 2 `shape()`
//! 在 [`super::capability::CapabilityMatrix::CURRENT`] 下显式报错，不在 resolve 或渲染期静默折叠。

use zenui_css_value_parse::value::CssValue;

use super::capability::CapabilityError;
use super::capability_calc::{
    as_ident_lower, is_length_percentage, is_non_negative_length_percentage, space_items,
};
use super::capability_paint::is_valid_position_with_vars;
use super::capability_values::unsupported;
use super::clip_path_ir::parse_svg_path_data;

pub(super) fn check_s04_isolation(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(as_ident_lower(value).as_deref(), Some("auto" | "isolate")) {
        return Ok(());
    }
    Err(unsupported!(
        "isolation",
        raw_value,
        "`isolation` only accepts `auto` or `isolate`",
        "use `isolation: auto` or `isolation: isolate`",
    ))
}

pub(super) fn check_s04_pointer_events(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(as_ident_lower(value).as_deref(), Some("auto" | "none")) {
        return Ok(());
    }
    if matches!(
        as_ident_lower(value).as_deref(),
        Some(
            "visiblepainted"
                | "visiblefill"
                | "visiblestroke"
                | "visible"
                | "painted"
                | "fill"
                | "stroke"
                | "all"
                | "bounding-box"
        )
    ) {
        return Err(unsupported!(
            "pointer-events",
            raw_value,
            "SVG-specific `pointer-events` keywords are outside ZenUI's 2D desktop hit-testing model",
            "use `pointer-events: auto` or `pointer-events: none`",
        ));
    }
    Err(unsupported!(
        "pointer-events",
        raw_value,
        "`pointer-events` only accepts `auto` or `none`",
        "use `pointer-events: auto` or `pointer-events: none`",
    ))
}

pub(super) fn check_s04_user_select(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if matches!(
        as_ident_lower(value).as_deref(),
        Some("auto" | "none" | "text" | "all")
    ) {
        return Ok(());
    }
    Err(unsupported!(
        prop_name,
        raw_value,
        "`user-select` only accepts `auto`, `none`, `text`, or `all`",
        "use `auto`, `none`, `text`, or `all`",
    ))
}

fn is_var(v: &CssValue) -> bool {
    matches!(v, CssValue::Var { .. })
}

fn is_desktop_geometry_box(v: &CssValue) -> bool {
    matches!(
        as_ident_lower(v).as_deref(),
        Some("margin-box" | "border-box" | "padding-box" | "content-box")
    )
}

fn is_svg_geometry_box(v: &CssValue) -> bool {
    matches!(
        as_ident_lower(v).as_deref(),
        Some("fill-box" | "stroke-box" | "view-box")
    )
}

fn is_shape_radius_token(v: &CssValue) -> bool {
    matches!(
        as_ident_lower(v).as_deref(),
        Some("closest-side" | "farthest-side")
    ) || is_non_negative_length_percentage(v)
}

fn is_valid_round_radius_clause(items: &[CssValue]) -> bool {
    if items.is_empty() {
        return false;
    }
    if items.iter().any(is_var) {
        let slash_count = items
            .iter()
            .filter(|t| matches!(t, CssValue::Delim('/')))
            .count();
        if slash_count > 1 {
            return false;
        }
        return items.iter().all(|t| {
            is_var(t)
                || matches!(t, CssValue::Delim('/'))
                || matches!(
                    t,
                    CssValue::Ratio {
                        numerator,
                        denominator
                    } if *numerator == 0.0 && *denominator == 0.0
                )
                || is_non_negative_length_percentage(t)
        });
    }
    if let [
        CssValue::Ratio {
            numerator,
            denominator,
        },
    ] = items
    {
        return *numerator == 0.0 && *denominator == 0.0;
    }
    if let Some(slash) = items.iter().position(|t| matches!(t, CssValue::Delim('/'))) {
        let lhs = &items[..slash];
        let rhs = &items[slash + 1..];
        (1..=4).contains(&lhs.len())
            && (1..=4).contains(&rhs.len())
            && lhs.iter().all(is_non_negative_length_percentage)
            && rhs.iter().all(is_non_negative_length_percentage)
    } else {
        (1..=4).contains(&items.len()) && items.iter().all(is_non_negative_length_percentage)
    }
}

fn is_supported_basic_shape_fn(
    name: &str,
    args: &[CssValue],
    raw_value: &str,
) -> Result<bool, CapabilityError> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "url" => Err(unsupported!(
            "clip-path",
            raw_value,
            "SVG `url()` clip-path references are outside ZenUI's 2D desktop rendering model",
            "use a CSS `<basic-shape>` (`inset()`, `xywh()`, `rect()`, `circle()`, `ellipse()`, `polygon()`, `path()`) or a desktop `<geometry-box>`",
        )),
        "shape" => Err(unsupported!(
            "clip-path",
            raw_value,
            "CSS Shapes 2 `shape()` is outside ZenUI's `clip-path` vocabulary",
            "use `path(\"...\")`, `polygon()`, `inset()`, `circle()`, or `ellipse()` instead",
        )),
        "inset" | "xywh" | "rect" => {
            if args.is_empty() || (args.len() == 1 && matches!(args[0], CssValue::Empty)) {
                return Ok(false);
            }
            if args.len() != 1 {
                return Ok(false);
            }
            if is_var(&args[0]) {
                return Ok(true);
            }
            let Some(parts) = space_items(&args[0]) else {
                return Ok(false);
            };
            let round_positions: Vec<usize> = parts
                .iter()
                .enumerate()
                .filter_map(|(i, t)| (as_ident_lower(t).as_deref() == Some("round")).then_some(i))
                .collect();
            let (head, round_part) = match round_positions.as_slice() {
                [] => (parts, None),
                &[idx] => (&parts[..idx], Some(&parts[idx + 1..])),
                _ => return Ok(false),
            };
            if let Some(r) = round_part
                && !is_valid_round_radius_clause(r)
            {
                return Ok(false);
            }
            let has_var = head.iter().any(is_var);
            if has_var {
                let ok = !head.is_empty()
                    && head.len() <= 4
                    && head.iter().all(|t| {
                        is_var(t)
                            || match lower.as_str() {
                                "rect" => {
                                    as_ident_lower(t).as_deref() == Some("auto")
                                        || is_length_percentage(t)
                                }
                                _ => is_length_percentage(t),
                            }
                    });
                return Ok(ok);
            }
            let ok = match lower.as_str() {
                "inset" => (1..=4).contains(&head.len()) && head.iter().all(is_length_percentage),
                "xywh" => {
                    head.len() == 4
                        && is_length_percentage(&head[0])
                        && is_length_percentage(&head[1])
                        && is_non_negative_length_percentage(&head[2])
                        && is_non_negative_length_percentage(&head[3])
                }
                "rect" => {
                    head.len() == 4
                        && head.iter().all(|t| {
                            as_ident_lower(t).as_deref() == Some("auto") || is_length_percentage(t)
                        })
                }
                _ => false,
            };
            Ok(ok)
        }
        "circle" | "ellipse" => {
            if args.is_empty() || (args.len() == 1 && matches!(args[0], CssValue::Empty)) {
                return Ok(true);
            }
            if args.len() != 1 {
                return Ok(false);
            }
            if is_var(&args[0]) {
                return Ok(true);
            }
            let Some(parts) = space_items(&args[0]) else {
                return Ok(false);
            };
            let is_ellipse = lower == "ellipse";
            let at_positions: Vec<usize> = parts
                .iter()
                .enumerate()
                .filter_map(|(i, t)| (as_ident_lower(t).as_deref() == Some("at")).then_some(i))
                .collect();
            let (radii, pos) = match at_positions.as_slice() {
                [] => (parts, None),
                &[idx] => (&parts[..idx], Some(&parts[idx + 1..])),
                _ => return Ok(false),
            };
            if let Some(pos_items) = pos {
                if pos_items.is_empty() {
                    return Ok(false);
                }
                let refs: Vec<&CssValue> = pos_items.iter().collect();
                if !is_valid_position_with_vars(&refs, false, 4) {
                    return Ok(false);
                }
            }
            let has_var = radii.iter().any(is_var);
            if has_var {
                let max_r = if is_ellipse { 2 } else { 1 };
                return Ok(radii.len() <= max_r
                    && radii.iter().all(|t| is_var(t) || is_shape_radius_token(t)));
            }
            let ok = if is_ellipse {
                (radii.is_empty() || (radii.len() == 2 && radii.iter().all(is_shape_radius_token)))
                    && (!radii.is_empty() || pos.is_some())
            } else {
                (radii.is_empty() || (radii.len() == 1 && is_shape_radius_token(&radii[0])))
                    && (!radii.is_empty() || pos.is_some())
            };
            Ok(ok)
        }
        "polygon" => {
            if args.is_empty() || (args.len() == 1 && matches!(args[0], CssValue::Empty)) {
                return Ok(false);
            }
            let (has_rule, pts) = match args.first() {
                Some(first)
                    if matches!(
                        as_ident_lower(first).as_deref(),
                        Some("nonzero" | "evenodd")
                    ) =>
                {
                    (true, &args[1..])
                }
                _ => (false, args),
            };
            if pts.is_empty() {
                return Ok(!has_rule && args.len() == 1 && is_var(&args[0]));
            }
            let ok = pts.iter().all(|p| {
                if is_var(p) {
                    return true;
                }
                let Some(xy) = space_items(p) else {
                    return false;
                };
                if xy.iter().any(is_var) {
                    (1..=2).contains(&xy.len())
                        && xy.iter().all(|t| is_var(t) || is_length_percentage(t))
                } else {
                    xy.len() == 2 && is_length_percentage(&xy[0]) && is_length_percentage(&xy[1])
                }
            });
            Ok(ok)
        }
        "path" => {
            let ok = match args {
                [v] if is_var(v) => true,
                [CssValue::String(d)] => parse_svg_path_data(d).is_some(),
                [rule, second] => {
                    let rule_ok = is_var(rule)
                        || matches!(as_ident_lower(rule).as_deref(), Some("nonzero" | "evenodd"));
                    let data_ok = is_var(second)
                        || matches!(second, CssValue::String(d) if parse_svg_path_data(d).is_some());
                    rule_ok && data_ok
                }
                _ => false,
            };
            Ok(ok)
        }
        _ => Ok(false),
    }
}

pub(super) fn check_s04_clip_path(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if let CssValue::Function { name, args } = value {
        if is_supported_basic_shape_fn(name, args, raw_value)? {
            return Ok(());
        }
        return Err(unsupported!(
            "clip-path",
            raw_value,
            "invalid or unsupported `<basic-shape>` in `clip-path`",
            "use `none`, a desktop `<geometry-box>`, or `inset()` / `xywh()` / `rect()` / `circle()` / `ellipse()` / `polygon()` / `path()`",
        ));
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported!(
            "clip-path",
            raw_value,
            "invalid `clip-path` value",
            "use `none`, a desktop `<geometry-box>`, or a CSS `<basic-shape>`",
        ));
    };
    if items.is_empty() || items.len() > 2 {
        return Err(unsupported!(
            "clip-path",
            raw_value,
            "`clip-path` accepts `none` or at most one `<basic-shape>` and one `<geometry-box>`",
            "use `none`, a desktop `<geometry-box>`, or `[<basic-shape> || <geometry-box>]`",
        ));
    }
    let mut saw_shape = false;
    let mut saw_box = false;
    let mut saw_var = false;
    for item in items {
        if is_var(item) {
            saw_var = true;
            continue;
        }
        if is_svg_geometry_box(item) {
            return Err(unsupported!(
                "clip-path",
                raw_value,
                "SVG `<geometry-box>` keywords (`fill-box`, `stroke-box`, `view-box`) are outside ZenUI's 2D desktop box model",
                "use `border-box`, `padding-box`, `content-box`, or `margin-box`",
            ));
        }
        if is_desktop_geometry_box(item) {
            if saw_box {
                return Err(unsupported!(
                    "clip-path",
                    raw_value,
                    "duplicate `<geometry-box>` in `clip-path`",
                    "provide at most one `<geometry-box>`",
                ));
            }
            saw_box = true;
        } else if let CssValue::Function { name, args } = item {
            if saw_shape {
                return Err(unsupported!(
                    "clip-path",
                    raw_value,
                    "duplicate `<basic-shape>` in `clip-path`",
                    "provide at most one `<basic-shape>`",
                ));
            }
            if !is_supported_basic_shape_fn(name, args, raw_value)? {
                return Err(unsupported!(
                    "clip-path",
                    raw_value,
                    "invalid or unsupported `<basic-shape>` in `clip-path`",
                    "use `inset()`, `xywh()`, `rect()`, `circle()`, `ellipse()`, `polygon()`, or `path()`",
                ));
            }
            saw_shape = true;
        } else {
            return Err(unsupported!(
                "clip-path",
                raw_value,
                "invalid `clip-path` component",
                "use `none`, a desktop `<geometry-box>` (`border-box`, `padding-box`, `content-box`, `margin-box`), or a `<basic-shape>`",
            ));
        }
    }
    if saw_shape || saw_box || saw_var {
        Ok(())
    } else {
        Err(unsupported!(
            "clip-path",
            raw_value,
            "invalid `clip-path` value",
            "use `none`, a desktop `<geometry-box>`, or a CSS `<basic-shape>`",
        ))
    }
}
