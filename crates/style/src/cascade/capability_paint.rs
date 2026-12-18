//! S01 能力矩阵的绘制（边框、背景、阴影、2D 变换与网格）校验。

use zenui_css::value::{CssValue, ListSeparator, Unit};

use super::capability::CapabilityError;
use super::capability_calc::{CalcExpected, check_calc_type, is_valid_calc_integer};
use super::capability_images::is_deferred_bg_image_value;
use super::capability_values::{
    as_ident_lower, deferred, function_first_arg_numbers_are_integers, is_angle_value,
    is_border_width_token, is_color_value, is_finite_number, is_length_percentage, is_length_unit,
    is_length_value, is_non_negative_length_percentage, is_non_negative_length_value,
    is_number_or_percentage, space_items, top_level_numbers_are_integers, unsupported,
};

pub(super) fn check_s01_border_color(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if is_color_value(value) {
        return Ok(());
    }
    if let Some(items) = space_items(value)
        && items.len() > 1
        && items.len() <= 4
        && items.iter().all(is_color_value)
    {
        return Err(deferred(
            "border-color",
            raw_value,
            "S03",
            "per-side `border-color` values land in step S03 (S01 supports one uniform border color)",
            Some("use a single uniform `border-color` in S01"),
        ));
    }
    Err(unsupported(
        "border-color",
        raw_value,
        "expected a single CSS color value for `border-color`",
        "use a single CSS color such as `#e5e7eb` or `var(--color-border)`",
    ))
}

pub(super) fn check_s01_border_radius(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if is_non_negative_length_percentage(value) {
        return Ok(());
    }
    // `0 / 0` 会被值解析器折叠为 `CssValue::Ratio { 0.0, 0.0 }`，按 CSS 背景与边框规范属于合法椭圆圆角。
    if matches!(
        value,
        CssValue::Ratio {
            numerator,
            denominator
        } if *numerator == 0.0 && *denominator == 0.0
    ) {
        return Err(deferred(
            "border-radius",
            raw_value,
            "S03",
            "per-corner and elliptical `border-radius` values land in step S03 (S01 supports one uniform corner radius)",
            Some("use a single uniform `border-radius` such as `8px` or `rounded-lg` in S01"),
        ));
    }
    if let Some(items) = space_items(value)
        && items.len() > 1
    {
        let slashes: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| matches!(it, CssValue::Delim('/')).then_some(i))
            .collect();
        let valid_side = |side: &[CssValue]| {
            (1..=4).contains(&side.len()) && side.iter().all(is_non_negative_length_percentage)
        };
        let valid_multi = match slashes.as_slice() {
            [] => valid_side(items),
            &[slash] => valid_side(&items[..slash]) && valid_side(&items[slash + 1..]),
            _ => false,
        };
        if valid_multi {
            return Err(deferred(
                "border-radius",
                raw_value,
                "S03",
                "per-corner and elliptical `border-radius` values land in step S03 (S01 supports one uniform corner radius)",
                Some("use a single uniform `border-radius` such as `8px` or `rounded-lg` in S01"),
            ));
        }
    }
    Err(unsupported(
        "border-radius",
        raw_value,
        "`border-radius` expects a non-negative CSS length or percentage",
        "use a uniform non-negative length such as `8px`, `0.5rem`, or `calc(infinity * 1px)`",
    ))
}

pub(super) fn check_s01_stroke_style_only(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if let Some(kw) = as_ident_lower(value) {
        if matches!(kw.as_str(), "solid" | "none")
            || (kw == "hidden" && prop_name != "outline-style")
        {
            return Ok(());
        }
        if matches!(
            kw.as_str(),
            "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
        ) || (kw == "auto" && prop_name == "outline-style")
        {
            return Err(deferred(
                prop_name,
                raw_value,
                "S03",
                "non-solid border and outline strokes land in step S03",
                Some("use `solid`, `none`, or `hidden` (for borders)"),
            ));
        }
    }
    if prop_name != "outline-style"
        && let Some(items) = space_items(value)
        && items.len() > 1
        && items.len() <= 4
        && items.iter().all(|it| {
            matches!(it, CssValue::Var { .. })
                || matches!(
                    as_ident_lower(it).as_deref(),
                    Some(
                        "solid"
                            | "none"
                            | "dashed"
                            | "dotted"
                            | "double"
                            | "groove"
                            | "ridge"
                            | "inset"
                            | "outset"
                            | "hidden"
                    )
                )
        })
    {
        return Err(deferred(
            prop_name,
            raw_value,
            "S03",
            "per-side border styles land in step S03 (S01 supports a single uniform style)",
            Some("use a single `solid` or `none` value in S01"),
        ));
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "unsupported border/outline style value",
        "use `solid` or `none`",
    ))
}

pub(super) fn check_s01_stroke_shorthand(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid border/outline shorthand",
            "use `<width> solid <color>` or `none`",
        ));
    };
    if items.is_empty() || items.len() > 3 {
        return Err(unsupported(
            prop_name,
            raw_value,
            "border/outline shorthand accepts 1 to 3 components (`<width> <style> <color>`)",
            "use `<width> solid <color>` or `none`",
        ));
    }
    let mut saw_width = false;
    let mut saw_style = false;
    let mut saw_deferred_style = false;
    let mut saw_color = false;
    let is_outline = prop_name == "outline";
    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            continue;
        }
        if let Some(kw) = as_ident_lower(item) {
            let is_supported_style =
                matches!(kw.as_str(), "solid" | "none") || (!is_outline && kw == "hidden");
            // 按 CSS UI Level 4 与 Chrome：`outline` 简写中的 `auto` 属于 `<outline-style>`（如 `outline: auto` / `outline: 2px auto red`），
            // 而 `hidden` 仅对 `border` 有效（S02 起 `border-style: hidden` 将边框宽度归零）。
            let is_deferred_style = matches!(
                kw.as_str(),
                "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
            ) || (is_outline && kw == "auto");
            if is_supported_style || is_deferred_style {
                if saw_style {
                    return Err(unsupported(
                        prop_name,
                        raw_value,
                        "duplicate style token in shorthand",
                        "specify at most one border/outline style",
                    ));
                }
                saw_style = true;
                saw_deferred_style |= is_deferred_style;
                continue;
            }
        }
        if !saw_width && is_border_width_token(item) {
            saw_width = true;
            continue;
        }
        if !saw_color && is_color_value(item) {
            saw_color = true;
            continue;
        }
        return Err(unsupported(
            prop_name,
            raw_value,
            "unsupported component in border/outline shorthand",
            "use `<width> solid <color>` or `none`",
        ));
    }
    if saw_deferred_style {
        return Err(deferred(
            prop_name,
            raw_value,
            "S03",
            "non-solid border and outline strokes land in step S03",
            Some("use `solid` or `none` in S01"),
        ));
    }
    Ok(())
}

pub(super) fn check_s01_border_width_list(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_items: usize,
) -> Result<(), CapabilityError> {
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid border/outline width",
            "use a CSS length such as `1px` or `0`",
        ));
    };
    if items.is_empty() || items.len() > max_items {
        return Err(unsupported(
            prop_name,
            raw_value,
            "unexpected number of border width components",
            "provide 1 to 4 border widths",
        ));
    }
    for item in items {
        if !is_border_width_token(item) {
            return Err(unsupported(
                prop_name,
                raw_value,
                "invalid border/outline width token",
                "use a CSS length (`1px`, `0`, `thin`, `medium`, `thick`) or `var(--...)`",
            ));
        }
    }
    Ok(())
}

pub(super) fn check_s01_background(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if is_color_value(value) || as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    // 检查是否包含 `background-attachment`（永久不支持）。
    if contains_ident_recursive(value, &["fixed", "local", "scroll"]) {
        return Err(unsupported(
            "background",
            raw_value,
            "fixed/local/scroll `background-attachment` is not supported in ZenUI",
            "use a solid `background-color` or position a dedicated background layer explicitly",
        ));
    }
    // 仅对合法的 CSS 背景图层/渐变/平铺/定位/尺寸/裁剪/多层简写返回 Deferred(S03)；非法标识符直接报 Unsupported。
    if is_deferred_s03_background(value) {
        return Err(deferred(
            "background",
            raw_value,
            "S03",
            "background image layers, gradients, repeat/position/size/clip/origin, and multi-layer shorthands land in step S03",
            Some("use a single solid or `color-mix()` `background-color` in S01"),
        ));
    }
    Err(unsupported(
        "background",
        raw_value,
        "unsupported `background` shorthand value",
        "use a single solid or `color-mix()` `background-color`",
    ))
}

fn is_bg_image_fn(v: &CssValue) -> bool {
    is_deferred_bg_image_value(v)
}

/// 按 CSS Backgrounds & Borders Level 3 / CSS Values Level 4 校验 `<bg-position>` / `<position>`。
///
/// `allow_three_value` 为 `true` 时放行 `<bg-position>` 的 3 值边偏移写法（如 `top left 10px`），
/// 为 `false` 时按 CSS Values 4 `<position>` 仅允许 1、2 或 4 值（用于渐变 `at <position>`）。
pub(super) fn is_valid_position(tokens: &[&CssValue], allow_three_value: bool) -> bool {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PosKind {
        HorizEdge,
        VertEdge,
        Center,
        LenPct,
    }
    let classify = |v: &CssValue| -> Option<PosKind> {
        match as_ident_lower(v).as_deref() {
            Some("left" | "right") => Some(PosKind::HorizEdge),
            Some("top" | "bottom") => Some(PosKind::VertEdge),
            Some("center") => Some(PosKind::Center),
            _ if is_length_percentage(v) => Some(PosKind::LenPct),
            _ => None,
        }
    };
    let mut kinds = Vec::with_capacity(tokens.len());
    for tok in tokens {
        let Some(k) = classify(tok) else {
            return false;
        };
        kinds.push(k);
    }
    use PosKind as K;
    match kinds.as_slice() {
        [] | [_] => true,
        [a, b] => !matches!(
            (a, b),
            (K::HorizEdge, K::HorizEdge)
                | (K::VertEdge, K::VertEdge)
                | (K::VertEdge, K::LenPct)
                | (K::LenPct, K::HorizEdge)
        ),
        [a, b, c] if allow_three_value => matches!(
            (a, b, c),
            (K::HorizEdge, K::LenPct, K::VertEdge | K::Center)
                | (K::VertEdge, K::LenPct, K::HorizEdge | K::Center)
                | (K::HorizEdge | K::Center, K::VertEdge, K::LenPct)
                | (K::VertEdge | K::Center, K::HorizEdge, K::LenPct)
        ),
        [a, b, c, d] => matches!(
            (a, b, c, d),
            (K::HorizEdge, K::LenPct, K::VertEdge, K::LenPct)
                | (K::VertEdge, K::LenPct, K::HorizEdge, K::LenPct)
        ),
        _ => false,
    }
}

/// 按 CSS Backgrounds & Borders Level 3 校验 `<bg-position>`（1–4 项合法轴向与边偏移语法）。
fn is_valid_bg_position(tokens: &[&CssValue]) -> bool {
    is_valid_position(tokens, true)
}

/// 按 CSS Backgrounds & Borders Level 3 逐层校验延后至 S03 的 `background` 简写：
/// 仅末层允许至多 1 个 `<color>`，每层至多 1 个 `<bg-image>`、1 组 `<repeat-style>`、
/// 2 个 `<visual-box>`（至多 1 个 `text`），且 `/` 必须紧跟在合法 `<position>` 之后并附带合法 `<bg-size>`。
fn is_valid_deferred_bg_layer(layer: &CssValue, is_final: bool) -> bool {
    // 独立 `<position> / <bg-size>` 为 `0 / 0` 时会被属性无关解析器折叠为 `CssValue::Ratio`。
    if let CssValue::Ratio {
        numerator,
        denominator,
    } = layer
    {
        return *numerator == 0.0 && *denominator == 0.0;
    }
    let Some(items) = space_items(layer) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut images = 0usize;
    let mut colors = 0usize;
    let mut repeat_count = 0usize;
    let mut repeat_locked = false;
    let mut repeat_ended = false;
    let mut boxes = 0usize;
    let mut saw_text_box = false;
    let mut pos_tokens: Vec<&CssValue> = Vec::new();
    let mut pos_has_var = false;
    let mut pos_ended = false;
    let mut saw_slash = false;
    let mut in_size = false;
    let mut size_count = 0usize;
    let mut size_keyword = false;
    let mut last_was_pos_or_var = false;
    let mut saw_var_in_size = false;

    for item in items {
        if matches!(item, CssValue::Var { .. }) {
            if in_size {
                saw_var_in_size = true;
            } else if !pos_ended {
                pos_has_var = true;
                last_was_pos_or_var = true;
            }
            continue;
        }
        if matches!(item, CssValue::Delim('/')) {
            if saw_slash || !last_was_pos_or_var {
                return false;
            }
            if !pos_has_var && !is_valid_bg_position(&pos_tokens) {
                return false;
            }
            saw_slash = true;
            pos_ended = true;
            in_size = true;
            last_was_pos_or_var = false;
            if repeat_count > 0 {
                repeat_ended = true;
            }
            continue;
        }
        if in_size {
            if let Some(kw) = as_ident_lower(item) {
                if matches!(kw.as_str(), "cover" | "contain") {
                    if size_count > 0 {
                        return false;
                    }
                    size_count = 1;
                    size_keyword = true;
                    in_size = false;
                    last_was_pos_or_var = false;
                    continue;
                }
                if kw == "auto" && !size_keyword && size_count < 2 {
                    size_count += 1;
                    if size_count == 2 {
                        in_size = false;
                    }
                    last_was_pos_or_var = false;
                    continue;
                }
            }
            if !size_keyword && size_count < 2 && is_non_negative_length_percentage(item) {
                size_count += 1;
                if size_count == 2 {
                    in_size = false;
                }
                last_was_pos_or_var = false;
                continue;
            }
            if size_count == 0 && !saw_var_in_size {
                return false;
            }
            in_size = false;
        }
        if is_bg_image_fn(item) || as_ident_lower(item).as_deref() == Some("none") {
            images += 1;
            if images > 1 {
                return false;
            }
            last_was_pos_or_var = false;
            if !pos_tokens.is_empty() {
                pos_ended = true;
            }
            if repeat_count > 0 {
                repeat_ended = true;
            }
            continue;
        }
        if let Some(kw) = as_ident_lower(item) {
            match kw.as_str() {
                "repeat-x" | "repeat-y" => {
                    if repeat_count > 0 {
                        return false;
                    }
                    repeat_count = 2;
                    repeat_locked = true;
                    repeat_ended = true;
                    last_was_pos_or_var = false;
                    if !pos_tokens.is_empty() {
                        pos_ended = true;
                    }
                    continue;
                }
                "repeat" | "space" | "round" | "no-repeat" => {
                    if repeat_locked || repeat_ended || repeat_count >= 2 {
                        return false;
                    }
                    repeat_count += 1;
                    last_was_pos_or_var = false;
                    if !pos_tokens.is_empty() {
                        pos_ended = true;
                    }
                    continue;
                }
                "border-box" | "padding-box" | "content-box" | "text" => {
                    if kw == "text" {
                        if saw_text_box {
                            return false;
                        }
                        saw_text_box = true;
                    }
                    boxes += 1;
                    if boxes > 2 {
                        return false;
                    }
                    last_was_pos_or_var = false;
                    if !pos_tokens.is_empty() {
                        pos_ended = true;
                    }
                    if repeat_count > 0 {
                        repeat_ended = true;
                    }
                    continue;
                }
                "top" | "bottom" | "left" | "right" | "center" => {
                    if pos_ended || pos_tokens.len() >= 4 {
                        return false;
                    }
                    pos_tokens.push(item);
                    last_was_pos_or_var = true;
                    if repeat_count > 0 {
                        repeat_ended = true;
                    }
                    continue;
                }
                _ => {}
            }
        }
        if is_length_percentage(item) {
            if pos_ended || pos_tokens.len() >= 4 {
                return false;
            }
            pos_tokens.push(item);
            last_was_pos_or_var = true;
            if repeat_count > 0 {
                repeat_ended = true;
            }
            continue;
        }
        if is_color_value(item) {
            if !is_final || colors >= 1 {
                return false;
            }
            colors += 1;
            last_was_pos_or_var = false;
            if !pos_tokens.is_empty() {
                pos_ended = true;
            }
            if repeat_count > 0 {
                repeat_ended = true;
            }
            continue;
        }
        return false;
    }
    if !pos_has_var && !is_valid_bg_position(&pos_tokens) {
        return false;
    }
    !(saw_slash && size_count == 0 && !saw_var_in_size)
}

fn is_deferred_s03_background(v: &CssValue) -> bool {
    match v {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => {
            !items.is_empty()
                && items
                    .iter()
                    .enumerate()
                    .all(|(idx, layer)| is_valid_deferred_bg_layer(layer, idx + 1 == items.len()))
        }
        other => is_valid_deferred_bg_layer(other, true),
    }
}

fn contains_ident_recursive(v: &CssValue, targets: &[&str]) -> bool {
    match v {
        CssValue::Ident(kw) => targets.contains(&kw.to_ascii_lowercase().as_str()),
        CssValue::List { items, .. } => {
            items.iter().any(|it| contains_ident_recursive(it, targets))
        }
        _ => false,
    }
}

fn validate_single_box_shadow_layer(
    layer: &CssValue,
    raw_value: &str,
) -> Result<bool, CapabilityError> {
    let Some(items) = space_items(layer) else {
        return Err(unsupported(
            "box-shadow",
            raw_value,
            "invalid `box-shadow` syntax",
            "use `none` or `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
        ));
    };
    // 用 60 状态位掩码自动机精确求解单层 `box-shadow`（含任意位置 `var()`）的可满足性：
    // `(lengths: 0..=4, run: 0=NotStarted|1=Active|2=Ended, has_color: 0..=1, has_inset: 0..=1)`。
    // 第 3 个长度（`lengths == 2`）为模糊半径（blur-radius），CSS 禁止负字面量；
    // 第 4 个长度（`lengths == 3`）为扩散半径（spread-radius），按 CSS Backgrounds & Borders Level 3 允许负值。
    const fn state_bit(lengths: usize, run: usize, color: usize, inset: usize) -> u64 {
        1u64 << (((lengths * 3 + run) * 2 + color) * 2 + inset)
    }
    fn for_each_state(mask: u64, mut f: impl FnMut(usize, usize, usize, usize)) {
        let mut rem = mask;
        while rem != 0 {
            let idx = rem.trailing_zeros() as usize;
            rem &= rem - 1;
            let inset = idx & 1;
            let color = (idx >> 1) & 1;
            let lr = idx >> 2;
            let run = lr % 3;
            let lengths = lr / 3;
            f(lengths, run, color, inset);
        }
    }
    let step_inset = |mask: u64| -> u64 {
        let mut next = 0u64;
        for_each_state(mask, |l, run, c, i| {
            if i == 0 {
                let nr = if run == 1 { 2 } else { run };
                next |= state_bit(l, nr, c, 1);
            }
        });
        next
    };
    let step_color = |mask: u64| -> u64 {
        let mut next = 0u64;
        for_each_state(mask, |l, run, c, i| {
            if c == 0 {
                let nr = if run == 1 { 2 } else { run };
                next |= state_bit(l, nr, 1, i);
            }
        });
        next
    };
    let step_length = |mask: u64, is_neg_literal: bool| -> u64 {
        let mut next = 0u64;
        for_each_state(mask, |l, run, c, i| {
            if run != 2 && l < 4 && !(l == 2 && is_neg_literal) {
                next |= state_bit(l + 1, 1, c, i);
            }
        });
        next
    };

    let mut states = state_bit(0, 0, 0, 0);
    let mut explicit_color_count = 0usize;
    let mut explicit_inset_count = 0usize;
    let mut explicit_run = 0u8; // 0=NotStarted, 1=Active, 2=Ended
    let mut var_after_ended_run = false;

    for item in items {
        if as_ident_lower(item).as_deref() == Some("inset") {
            if explicit_run == 1 {
                explicit_run = 2;
            }
            explicit_inset_count += 1;
            states = step_inset(states);
        } else if matches!(item, CssValue::Var { .. }) {
            if explicit_run == 2 {
                var_after_ended_run = true;
            }
            // `var(...)` 可展开为任意 0 或多个合法阴影分量序列（至多 6 步即达传递闭包不动点）。
            for _ in 0..6 {
                let expanded =
                    states | step_length(states, false) | step_color(states) | step_inset(states);
                if expanded == states {
                    break;
                }
                states = expanded;
            }
        } else if is_length_value(item) {
            let is_neg_literal = !is_non_negative_length_value(item);
            explicit_run = 1;
            states = step_length(states, is_neg_literal);
        } else if is_color_value(item) {
            if explicit_run == 1 {
                explicit_run = 2;
            }
            explicit_color_count += 1;
            states = step_color(states);
        } else {
            return Err(unsupported(
                "box-shadow",
                raw_value,
                "unsupported token in `box-shadow`",
                "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
            ));
        }
        if states == 0 {
            return Err(unsupported(
                "box-shadow",
                raw_value,
                "`box-shadow` requires 2 to 4 contiguous lengths (non-negative blur) and at most one color",
                "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
            ));
        }
    }
    // 保守 S01 门禁：长度序列已由颜色收尾后不再放行尾部 `var(...)`（如 `2px 4px red var(--extra)`），
    // 防止 S01 无法承载的尾部 `inset` 或多余令牌绕过静态校验。
    if var_after_ended_run && explicit_color_count >= 1 {
        return Err(unsupported(
            "box-shadow",
            raw_value,
            "`box-shadow` cannot have extra tokens after a trailing color",
            "place the color before or after all 2–4 length offsets",
        ));
    }
    let mut satisfiable = false;
    for_each_state(states, |l, _, _, _| {
        if (2..=4).contains(&l) {
            satisfiable = true;
        }
    });
    if satisfiable {
        Ok(explicit_inset_count > 0)
    } else {
        Err(unsupported(
            "box-shadow",
            raw_value,
            "`box-shadow` requires 2 to 4 contiguous lengths and at most one color",
            "use `<offset-x> <offset-y> [<blur> [<spread>]] [<color>]`",
        ))
    }
}

pub(super) fn check_s01_box_shadow(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    {
        if items.is_empty() {
            return Err(unsupported(
                "box-shadow",
                raw_value,
                "invalid empty `box-shadow` list",
                "use `none` or a valid shadow layer",
            ));
        }
        for layer in items {
            validate_single_box_shadow_layer(layer, raw_value)?;
        }
        return Err(deferred(
            "box-shadow",
            raw_value,
            "S03",
            "multi-layer shadow lists land in step S03 (S01 supports a single non-inset shadow)",
            Some("use a single `box-shadow` value in S01"),
        ));
    }
    let has_inset = validate_single_box_shadow_layer(value, raw_value)?;
    if has_inset {
        return Err(deferred(
            "box-shadow",
            raw_value,
            "S03",
            "`inset` box shadows land in step S03 (S01 `Shadow` paints outer shadows only)",
            Some("use an outer `box-shadow` without `inset` in S01"),
        ));
    }
    Ok(())
}

fn is_scale_arg(v: &CssValue) -> bool {
    is_number_or_percentage(v)
}

/// CSS Transforms 1 函数式 `rotate(<angle> | <zero>)` / `skew(<angle> | <zero>)` 额外允许无单位 `0`
/// （独立的 `rotate` 属性按 CSS Transforms 2 仅接受带单位 `<angle>`）。
fn is_transform_angle(v: &CssValue) -> bool {
    is_angle_value(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
}

pub(super) fn check_s01_transform(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "transform",
            raw_value,
            "invalid `transform` syntax",
            "use `none` or 2D `translate`, `scale`, and `rotate` functions",
        ));
    };
    let mut deferred_err: Option<CapabilityError> = None;
    for item in items {
        match item {
            CssValue::Var { .. } => {}
            CssValue::Function { name, args } => {
                let lower = name.to_ascii_lowercase();
                let err_3d = || {
                    Err(unsupported(
                        "transform",
                        raw_value,
                        "3D transforms are outside ZenUI's 2D paint transform model",
                        "use 2D `translate`, `scale`, and `rotate`",
                    ))
                };
                match lower.as_str() {
                    "translate" => {
                        if args.len() == 3 {
                            return err_3d();
                        }
                        if !(1..=2).contains(&args.len()) || !args.iter().all(is_length_percentage)
                        {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`translate()` expects 1 or 2 CSS lengths/percentages",
                                "use `translate(8px)` or `translate(8px, 4px)`",
                            ));
                        }
                    }
                    "translatex" | "translatey" => {
                        if args.len() != 1 || !is_length_percentage(&args[0]) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`translateX()`/`translateY()` expects a single CSS length/percentage",
                                "use `translateX(8px)` or `translateY(50%)`",
                            ));
                        }
                    }
                    "scale" => {
                        if args.len() == 3 {
                            return err_3d();
                        }
                        if !(1..=2).contains(&args.len()) || !args.iter().all(is_scale_arg) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`scale()` expects 1 or 2 numbers/percentages",
                                "use `scale(1.05)` or `scale(1, 0.5)`",
                            ));
                        }
                    }
                    "scalex" | "scaley" => {
                        if args.len() != 1 || !is_scale_arg(&args[0]) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`scaleX()`/`scaleY()` expects a single number/percentage",
                                "use `scaleX(0.5)` or `scaleY(120%)`",
                            ));
                        }
                    }
                    "rotate" | "rotatez" => {
                        if args.len() == 4 {
                            return err_3d();
                        }
                        if args.len() != 1 || !is_transform_angle(&args[0]) {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`rotate()`/`rotateZ()` expects a single 2D angle",
                                "use `rotate(45deg)` or `rotate(0.5turn)`",
                            ));
                        }
                    }
                    "matrix3d" | "perspective" | "rotate3d" | "rotatex" | "rotatey" | "scale3d"
                    | "scalez" | "translate3d" | "translatez" => return err_3d(),
                    "skew" => {
                        if (1..=2).contains(&args.len()) && args.iter().all(is_transform_angle) {
                            deferred_err.get_or_insert_with(|| {
                                deferred(
                                    "transform",
                                    raw_value,
                                    "S03",
                                    "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                                    Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                                )
                            });
                        } else {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`skew()` expects 1 or 2 CSS angles",
                                "use 2D `translate`, `scale`, or `rotate` in S01",
                            ));
                        }
                    }
                    "skewx" | "skewy" => {
                        if args.len() == 1 && is_transform_angle(&args[0]) {
                            deferred_err.get_or_insert_with(|| {
                                deferred(
                                    "transform",
                                    raw_value,
                                    "S03",
                                    "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                                    Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                                )
                            });
                        } else {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`skewX()`/`skewY()` expects a single CSS angle",
                                "use 2D `translate`, `scale`, or `rotate` in S01",
                            ));
                        }
                    }
                    "matrix" => {
                        if args.len() == 6 && args.iter().all(is_finite_number) {
                            deferred_err.get_or_insert_with(|| {
                                deferred(
                                    "transform",
                                    raw_value,
                                    "S03",
                                    "skew and arbitrary 2D matrix transforms land in step S03 (S01 supports 2D translate, scale, and rotate)",
                                    Some("use 2D `translate`, `scale`, or `rotate` in S01"),
                                )
                            });
                        } else {
                            return Err(unsupported(
                                "transform",
                                raw_value,
                                "`matrix()` expects 6 finite numbers",
                                "use 2D `translate`, `scale`, or `rotate` in S01",
                            ));
                        }
                    }
                    _ => {
                        return Err(unsupported(
                            "transform",
                            raw_value,
                            "unknown or unsupported `transform` function",
                            "use 2D `translate`, `scale`, or `rotate`",
                        ));
                    }
                }
            }
            _ => {
                return Err(unsupported(
                    "transform",
                    raw_value,
                    "invalid `transform` token",
                    "use `none` or 2D `translate`, `scale`, and `rotate` functions",
                ));
            }
        }
    }
    if let Some(err) = deferred_err {
        return Err(err);
    }
    Ok(())
}

pub(super) fn check_s01_translate(
    value: &CssValue,
    raw_value: &str,
) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "translate",
            raw_value,
            "invalid `translate` value",
            "use `none` or 2D `<x> [<y>]` lengths/percentages",
        ));
    };
    if items.len() >= 3 {
        return Err(unsupported(
            "translate",
            raw_value,
            "3D `translate` (Z axis) is outside ZenUI's 2D paint transform model",
            "use 2D `translate: <x> <y>`",
        ));
    }
    if items.iter().all(is_length_percentage) {
        Ok(())
    } else {
        Err(unsupported(
            "translate",
            raw_value,
            "`translate` components must be CSS lengths or percentages",
            "use lengths or percentages such as `translate: 8px 4px`",
        ))
    }
}

pub(super) fn check_s01_scale(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            "scale",
            raw_value,
            "invalid `scale` value",
            "use `none` or 2D `<x> [<y>]` numbers/percentages",
        ));
    };
    if items.len() >= 3 {
        return Err(unsupported(
            "scale",
            raw_value,
            "3D `scale` (Z axis) is outside ZenUI's 2D paint transform model",
            "use 2D `scale: <x> <y>`",
        ));
    }
    if items.iter().all(is_number_or_percentage) {
        Ok(())
    } else {
        Err(unsupported(
            "scale",
            raw_value,
            "`scale` components must be numbers or percentages",
            "use numbers or percentages such as `scale: 1.05` or `scale: 50% 100%`",
        ))
    }
}

pub(super) fn check_s01_rotate(value: &CssValue, raw_value: &str) -> Result<(), CapabilityError> {
    if as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if let Some(items) = space_items(value)
        && items.len() >= 2
    {
        return Err(unsupported(
            "rotate",
            raw_value,
            "3D axis `rotate` is outside ZenUI's 2D paint transform model",
            "use a single 2D angle such as `rotate: 45deg`",
        ));
    }
    if is_angle_value(value) {
        Ok(())
    } else {
        Err(unsupported(
            "rotate",
            raw_value,
            "`rotate` expects `none` or a 2D angle (`deg`, `rad`, `turn`, `grad`)",
            "use a single 2D angle such as `rotate: 45deg`",
        ))
    }
}

fn in_nonzero_grid_line_range(n: f64) -> bool {
    n.is_finite()
        && n.fract() == 0.0
        && n != 0.0
        && n >= f64::from(i16::MIN)
        && n <= f64::from(i16::MAX)
}

fn in_positive_grid_count_range(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0 && n >= 1.0 && n <= f64::from(u16::MAX)
}

fn is_nonzero_grid_integer(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if in_nonzero_grid_line_range(*n))
        || matches!(v, CssValue::Calc(e) if is_valid_calc_integer(e, in_nonzero_grid_line_range))
        || matches!(v, CssValue::Var { .. })
}

fn is_positive_grid_integer(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if in_positive_grid_count_range(*n))
        || matches!(v, CssValue::Calc(e) if is_valid_calc_integer(e, in_positive_grid_count_range))
        || matches!(v, CssValue::Var { .. })
}

pub(super) fn check_s01_grid_placement(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    max_slashes: usize,
) -> Result<(), CapabilityError> {
    if !top_level_numbers_are_integers(raw_value) {
        return Err(unsupported(
            prop_name,
            raw_value,
            "grid line numbers and spans must be CSS `<integer>` tokens",
            "use non-zero integer line numbers such as `1`, `-1`, or `span 2`",
        ));
    }
    // 简写 `grid-column: 1 / -1`、`grid-row: 1 / 3`、`grid-area: 1 / 2` 在属性无关值解析器中被折叠为 `CssValue::Ratio`。
    if max_slashes > 0
        && let CssValue::Ratio {
            numerator,
            denominator,
        } = value
        && in_nonzero_grid_line_range(*numerator)
        && in_nonzero_grid_line_range(*denominator)
    {
        return Ok(());
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid placement value",
            "use `auto`, a non-zero integer, `span <n>`, or `/` separated grid lines",
        ));
    };
    let is_grid_ident = |v: &CssValue| -> bool {
        matches!(v, CssValue::Var { .. })
            || super::value::extract_custom_ident_excluding(v, &["auto", "span"]).is_some()
    };
    let is_valid_side = |side: &[CssValue]| -> bool {
        match side {
            [CssValue::Var { .. }] => true,
            [v] if as_ident_lower(v).as_deref() == Some("auto") => true,
            [v] if is_nonzero_grid_integer(v) || is_grid_ident(v) => true,
            [a, b] => {
                (is_nonzero_grid_integer(a) && is_grid_ident(b))
                    || (is_grid_ident(a) && is_nonzero_grid_integer(b))
                    || (as_ident_lower(a).as_deref() == Some("span")
                        && (is_positive_grid_integer(b) || is_grid_ident(b)))
                    || ((is_positive_grid_integer(a) || is_grid_ident(a))
                        && as_ident_lower(b).as_deref() == Some("span"))
            }
            [a, b, c] => {
                let pair_ok = |x: &CssValue, y: &CssValue| {
                    (is_positive_grid_integer(x) && is_grid_ident(y))
                        || (is_grid_ident(x) && is_positive_grid_integer(y))
                };
                (as_ident_lower(a).as_deref() == Some("span") && pair_ok(b, c))
                    || (pair_ok(a, b) && as_ident_lower(c).as_deref() == Some("span"))
            }
            _ => false,
        }
    };
    let mut parts: Vec<&[CssValue]> = Vec::with_capacity(max_slashes + 1);
    let mut start = 0usize;
    for (idx, item) in items.iter().enumerate() {
        if matches!(item, CssValue::Delim('/')) {
            parts.push(&items[start..idx]);
            start = idx + 1;
        }
    }
    parts.push(&items[start..]);
    if parts.len() <= max_slashes + 1
        && parts
            .iter()
            .all(|part| !part.is_empty() && is_valid_side(part))
    {
        return Ok(());
    }
    Err(unsupported(
        prop_name,
        raw_value,
        "invalid grid placement value",
        if max_slashes > 0 {
            "use `auto`, a non-zero integer, `span <n>`, or `/` separated grid lines"
        } else {
            "use `auto`, a non-zero integer, or `span <n>` (without `/` on `*-start`/`*-end`)"
        },
    ))
}

fn is_grid_track_breadth(v: &CssValue, allow_flex: bool) -> bool {
    match v {
        CssValue::Var { .. } => true,
        CssValue::Calc(e) => check_calc_type(e, CalcExpected::LengthPercentage, true),
        CssValue::Ident(kw) => {
            matches!(
                kw.to_ascii_lowercase().as_str(),
                "auto" | "min-content" | "max-content"
            )
        }
        CssValue::Dimension { value, unit } => {
            value.is_finite()
                && *value >= 0.0
                && (is_length_unit(unit) || (allow_flex && matches!(unit, Unit::Fr)))
        }
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Number(n) => *n == 0.0,
        _ => false,
    }
}

/// CSS Grid `<fixed-breadth>`：非负 `<length-percentage>`（含 `0`、`calc()` 与 `var()`）。
fn is_grid_fixed_breadth(v: &CssValue) -> bool {
    is_non_negative_length_percentage(v)
}

/// CSS Grid `<fixed-size>`：`<fixed-breadth>`、`minmax(<fixed-breadth>, <track-breadth>)`
/// 或 `minmax(<inflexible-breadth>, <fixed-breadth>)`。
fn is_grid_fixed_size(v: &CssValue) -> bool {
    if is_grid_fixed_breadth(v) {
        return true;
    }
    if let CssValue::Function { name, args } = v
        && name.eq_ignore_ascii_case("minmax")
        && args.len() == 2
    {
        return (is_grid_fixed_breadth(&args[0]) && is_grid_track_breadth(&args[1], true))
            || (is_grid_track_breadth(&args[0], false) && is_grid_fixed_breadth(&args[1]));
    }
    false
}

fn is_auto_repeat_fn(v: &CssValue) -> bool {
    matches!(
        v,
        CssValue::Function { name, args }
            if name.eq_ignore_ascii_case("repeat")
                && args.len() == 2
                && matches!(
                    as_ident_lower(&args[0]).as_deref(),
                    Some("auto-fill" | "auto-fit")
                )
    )
}

fn is_grid_track_item(v: &CssValue, allow_repeat: bool, fixed_only: bool) -> bool {
    if fixed_only {
        if is_grid_fixed_size(v) {
            return true;
        }
    } else if is_grid_track_breadth(v, true) {
        return true;
    }
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "minmax" if !fixed_only => {
            args.len() == 2
                && is_grid_track_breadth(&args[0], false)
                && is_grid_track_breadth(&args[1], true)
        }
        "fit-content" if !fixed_only => {
            args.len() == 1 && is_non_negative_length_percentage(&args[0])
        }
        "repeat" if allow_repeat => {
            if args.len() != 2 {
                return false;
            }
            let is_auto = matches!(
                as_ident_lower(&args[0]).as_deref(),
                Some("auto-fill" | "auto-fit")
            );
            let valid_count = is_auto || is_positive_grid_integer(&args[0]);
            if !valid_count {
                return false;
            }
            let Some(track_list) = space_items(&args[1]) else {
                return false;
            };
            // CSS Grid 1 `<auto-repeat>` 内部轨道以及含 `<auto-repeat>` 列表中的固定 `repeat()` 都只能含 `<fixed-size>`。
            let inner_fixed_only = fixed_only || is_auto;
            let mut prev_bracket = false;
            let mut inner_tracks = 0usize;
            for it in track_list {
                if super::decl_validate_fn::is_valid_line_names_block(it) {
                    if prev_bracket {
                        return false;
                    }
                    prev_bracket = true;
                } else if is_grid_track_item(it, false, inner_fixed_only) {
                    inner_tracks += 1;
                    prev_bracket = false;
                } else {
                    return false;
                }
            }
            inner_tracks > 0
        }
        _ => false,
    }
}

pub(super) fn check_s01_grid_tracks(
    prop_name: &str,
    value: &CssValue,
    raw_value: &str,
    is_template: bool,
) -> Result<(), CapabilityError> {
    if is_template && as_ident_lower(value).as_deref() == Some("none") {
        return Ok(());
    }
    if is_template && !function_first_arg_numbers_are_integers(raw_value, "repeat") {
        return Err(unsupported(
            prop_name,
            raw_value,
            "`repeat()` track count must be a CSS `<integer>` token",
            "use a positive integer such as `repeat(2, 1fr)` or `repeat(auto-fit, minmax(0, 1fr))`",
        ));
    }
    let Some(items) = space_items(value) else {
        return Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid track sizing list",
            "use `none`, `auto`, lengths, `fr` tracks, `minmax(...)`, or `repeat(...)`",
        ));
    };
    let auto_repeat_count = items.iter().filter(|it| is_auto_repeat_fn(it)).count();
    if auto_repeat_count > 1 {
        return Err(unsupported(
            prop_name,
            raw_value,
            "grid track list may contain at most one `repeat(auto-fill|auto-fit, ...)`",
            "use a single `repeat(auto-fill|auto-fit, <fixed-size>+)` combined with fixed-size tracks",
        ));
    }
    // CSS Grid 1：轨道列表包含 `<auto-repeat>` 时，整条列表中其余所有轨道与固定 `repeat()` 都必须为 `<fixed-size>`。
    let require_fixed = is_template && auto_repeat_count == 1;
    let mut prev_bracket = false;
    let mut track_count = 0usize;
    let mut all_valid = !items.is_empty();
    for it in items {
        if is_template && super::decl_validate_fn::is_valid_line_names_block(it) {
            if prev_bracket {
                all_valid = false;
                break;
            }
            prev_bracket = true;
        } else if is_grid_track_item(it, is_template, require_fixed) {
            track_count += 1;
            prev_bracket = false;
        } else {
            all_valid = false;
            break;
        }
    }
    if all_valid && track_count > 0 {
        Ok(())
    } else {
        Err(unsupported(
            prop_name,
            raw_value,
            "invalid grid track sizing token",
            "use `none`, `auto`, non-negative lengths/`fr` tracks, `minmax(...)`, or `repeat(...)`",
        ))
    }
}
