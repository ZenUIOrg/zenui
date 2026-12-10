//! Tailwind CSS 4.3.5 `inferDataType` 任意值类型推导。
//!
//! 精确对应 Tailwind 4.3.5 上游 `inferDataType(value, types)` 与各原子谓词，
//! 供 `bg-*`、`font-*`、`shadow-*`/`inset-shadow-*`/`text-shadow-*`/`drop-shadow-*`
//! 等多目标工具在不带显式 `[type:...]` 提示时按与上游完全一致的优先级推导目标属性。

use crate::candidate::split_top_level;

/// Tailwind 4.3.5 支持识别的 19 个 CSS 数学函数名（不含 `(`，供 `inferDataType` 与运算符空白插值共用）。
pub(crate) const MATH_FUNCTION_NAMES: &[&str] = &[
    "calc", "min", "max", "clamp", "mod", "rem", "sin", "cos", "tan", "asin", "acos", "atan",
    "atan2", "pow", "sqrt", "hypot", "log", "exp", "round",
];

/// Tailwind 4.3.5 `isLength` 认可的 49 个长度单位（不含无单位 `0`）。
const LENGTH_UNITS: &[&str] = &[
    "cm", "mm", "Q", "in", "pc", "pt", "px", "em", "ex", "ch", "cap", "ic", "rem", "rex", "rch",
    "rcap", "ric", "lh", "rlh", "vw", "vh", "vmin", "vmax", "vb", "vi", "svw", "svh", "svi", "svb",
    "svmin", "svmax", "lvw", "lvh", "lvi", "lvb", "lvmin", "lvmax", "dvw", "dvh", "dvi", "dvb",
    "dvmin", "dvmax", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax",
];

/// 对应 Tailwind 4.3.5 `inferDataType(value, types)`：
/// 若 `value` 以 `var(` 开头返回 `None`，否则按 `types` 顺序返回首个匹配的数据类型名。
pub(super) fn infer_data_type(value: &str, types: &[&str]) -> Option<&'static str> {
    if value.starts_with("var(") {
        return None;
    }
    for &ty in types {
        let matched = match ty {
            "color" => is_color_value(value),
            "length" => is_length(value),
            "percentage" => is_percentage(value),
            "number" => is_number(value),
            "integer" => crate::candidate::is_canonical_non_negative_int(value),
            "url" => is_url(value),
            "position" => is_position(value),
            "bg-size" => is_bg_size(value),
            "line-width" => is_line_width(value),
            "image" => is_image(value),
            "family-name" => is_family_name(value),
            "generic-name" => is_generic_name(value),
            "absolute-size" => is_absolute_size(value),
            "relative-size" => is_relative_size(value),
            "angle" => is_angle(value),
            "vector" => is_vector(value),
            "ratio" => is_ratio(value),
            _ => false,
        };
        if matched {
            return Some(match ty {
                "color" => "color",
                "length" => "length",
                "percentage" => "percentage",
                "number" => "number",
                "integer" => "integer",
                "url" => "url",
                "position" => "position",
                "bg-size" => "bg-size",
                "line-width" => "line-width",
                "image" => "image",
                "family-name" => "family-name",
                "generic-name" => "generic-name",
                "absolute-size" => "absolute-size",
                "relative-size" => "relative-size",
                "angle" => "angle",
                "vector" => "vector",
                "ratio" => "ratio",
                _ => unreachable!(),
            });
        }
    }
    None
}

/// 对应 Tailwind 4.3.5 `hasMathFn`（含 `calc`/`min`/`max`/`clamp`/`round` 等 19 个函数）。
pub(super) fn has_math_fn(v: &str) -> bool {
    if !v.contains('(') {
        return false;
    }
    MATH_FUNCTION_NAMES.iter().any(|&name| {
        let mut rest = v;
        while let Some(pos) = rest.find(name) {
            if rest[pos + name.len()..].starts_with('(') {
                return true;
            }
            rest = &rest[pos + 1..];
        }
        false
    })
}

/// 精确匹配 `/^[+-]?\d*\.?\d+(?:[eE][+-]?\d+)?$/`。
pub(super) fn is_css_number_literal(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut i = 0;
    if matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let has_int = i > int_start;
    let mut has_frac = false;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        has_frac = i > frac_start;
        if !has_frac {
            return false;
        }
    }
    if !has_int && !has_frac {
        return false;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len()
}

/// 判断是否属于 CSS 命名颜色、系统颜色或 `transparent`/`currentcolor` 关键字（ASCII 大小写无关）。
pub(super) fn is_named_color_keyword(v: &str) -> bool {
    if !v.is_empty()
        && v.bytes().all(|b| b.is_ascii_alphabetic())
        && matches!(
            zenui_css::value::parse_value(v),
            Ok(zenui_css::value::CssValue::Color(
                zenui_css::value::CssColor::Named { .. }
            ))
        )
    {
        return true;
    }
    matches!(
        v.to_ascii_lowercase().as_str(),
        "transparent"
            | "currentcolor"
            | "canvas"
            | "canvastext"
            | "linktext"
            | "visitedtext"
            | "activetext"
            | "buttonface"
            | "buttontext"
            | "buttonborder"
            | "field"
            | "fieldtext"
            | "highlight"
            | "highlighttext"
            | "selecteditem"
            | "selecteditemtext"
            | "mark"
            | "marktext"
            | "graytext"
            | "accentcolor"
            | "accentcolortext"
    )
}

/// 判断是否以 CSS 颜色函数名或 `--alpha(` 开头（ASCII 大小写无关）。
pub(super) fn starts_with_color_fn(v: &str) -> bool {
    let Some((prefix, _)) = v.split_once('(') else {
        return false;
    };
    matches!(
        prefix.to_ascii_lowercase().as_str(),
        "rgb"
            | "rgba"
            | "hsl"
            | "hsla"
            | "hwb"
            | "color"
            | "lab"
            | "lch"
            | "oklab"
            | "oklch"
            | "light-dark"
            | "color-mix"
            | "--alpha"
    )
}

/// 对应 Tailwind 4.3.5 `isColor`。
pub(super) fn is_color_value(v: &str) -> bool {
    v.starts_with('#') || starts_with_color_fn(v) || is_named_color_keyword(v)
}

pub(super) fn is_number(v: &str) -> bool {
    is_css_number_literal(v) || has_math_fn(v)
}

pub(super) fn is_percentage(v: &str) -> bool {
    v.strip_suffix('%').is_some_and(is_css_number_literal) || has_math_fn(v)
}

/// 对应 Tailwind 4.3.5 `isLength`（要求带显式单位、`--spacing(` 或数学函数，无单位 `0` 返回 `false`）。
pub(super) fn is_length(v: &str) -> bool {
    if has_math_fn(v) {
        return true;
    }
    if v.as_bytes()
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"--spacing("))
    {
        return true;
    }
    for &unit in LENGTH_UNITS {
        if let Some(num) = v.strip_suffix(unit)
            && is_css_number_literal(num)
        {
            return true;
        }
    }
    false
}

pub(super) fn is_url(v: &str) -> bool {
    v.starts_with("url(") && v.ends_with(')')
}

fn is_gradient_fn(v: &str) -> bool {
    let rest = v.strip_prefix("repeating-").unwrap_or(v);
    rest.starts_with("linear-gradient(")
        || rest.starts_with("radial-gradient(")
        || rest.starts_with("conic-gradient(")
}

fn is_image_fn(v: &str) -> bool {
    v.starts_with("element(")
        || v.starts_with("image(")
        || v.starts_with("cross-fade(")
        || v.starts_with("image-set(")
}

/// 对应 Tailwind 4.3.5 `isImage`（按逗号切分原始段，不做段首尾裁剪，跳过 `var(...)` 并要求至少 1 个具体图像项）。
pub(super) fn is_image(v: &str) -> bool {
    let mut count = 0usize;
    for part in split_top_level(v, ',') {
        if part.starts_with("var(") {
            continue;
        }
        if is_url(part) || is_gradient_fn(part) || is_image_fn(part) {
            count += 1;
            continue;
        }
        return false;
    }
    count > 0
}

/// 对应 Tailwind 4.3.5 `isPosition`（空白分隔，跳过 `var(...)` 并要求至少 1 个具体关键字/长度/百分比）。
pub(super) fn is_position(v: &str) -> bool {
    let mut count = 0usize;
    for part in split_top_level(v, ' ') {
        if matches!(part, "center" | "top" | "right" | "bottom" | "left") {
            count += 1;
            continue;
        }
        if part.starts_with("var(") {
            continue;
        }
        if is_length(part) || is_percentage(part) {
            count += 1;
            continue;
        }
        return false;
    }
    count > 0
}

/// 对应 Tailwind 4.3.5 `isBackgroundSize`（按逗号切分原始段，不做段首尾裁剪，每段为 `cover`/`contain` 或 1–2 个 `auto`/长度/百分比）。
pub(super) fn is_bg_size(v: &str) -> bool {
    let mut count = 0usize;
    for part in split_top_level(v, ',') {
        if matches!(part, "cover" | "contain") {
            count += 1;
            continue;
        }
        let sub = split_top_level(part, ' ');
        if sub.len() != 1 && sub.len() != 2 {
            return false;
        }
        if sub
            .iter()
            .all(|&m| m == "auto" || is_length(m) || is_percentage(m))
        {
            count += 1;
        }
    }
    count > 0
}

pub(super) fn is_generic_name(v: &str) -> bool {
    matches!(
        v,
        "serif"
            | "sans-serif"
            | "monospace"
            | "cursive"
            | "fantasy"
            | "system-ui"
            | "ui-serif"
            | "ui-sans-serif"
            | "ui-monospace"
            | "ui-rounded"
            | "math"
            | "emoji"
            | "fangsong"
    )
}

/// 对应 Tailwind 4.3.5 `isFamilyName`（按逗号切分原始段，不做段首尾裁剪；各段不得以 ASCII 数字开头，且至少 1 段不以 `var(` 开头）。
pub(super) fn is_family_name(v: &str) -> bool {
    let mut count = 0usize;
    for part in split_top_level(v, ',') {
        if part.as_bytes().first().is_some_and(u8::is_ascii_digit) {
            return false;
        }
        if !part.starts_with("var(") {
            count += 1;
        }
    }
    count > 0
}

pub(super) fn is_line_width(v: &str) -> bool {
    split_top_level(v, ' ')
        .into_iter()
        .all(|t| is_length(t) || is_number(t) || matches!(t, "thin" | "medium" | "thick"))
}

pub(super) fn is_absolute_size(v: &str) -> bool {
    matches!(
        v,
        "xx-small"
            | "x-small"
            | "small"
            | "medium"
            | "large"
            | "x-large"
            | "xx-large"
            | "xxx-large"
    )
}

pub(super) fn is_relative_size(v: &str) -> bool {
    matches!(v, "larger" | "smaller")
}

pub(super) fn is_angle(v: &str) -> bool {
    for unit in ["deg", "rad", "grad", "turn"] {
        if let Some(num) = v.strip_suffix(unit)
            && is_css_number_literal(num)
        {
            return true;
        }
    }
    false
}

/// 对应 Tailwind 4.3.5 `isVector`（三个以一个或多个 ASCII 空格分隔的数值字面量，如 `1 0 0`）。
pub(super) fn is_vector(v: &str) -> bool {
    let parts: Vec<&str> = v.split(' ').filter(|s| !s.is_empty()).collect();
    parts.len() == 3
        && !v.starts_with(' ')
        && !v.ends_with(' ')
        && parts.iter().all(|p| is_css_number_literal(p))
}

/// 对应 Tailwind 4.3.5 `isRatio`（`<num> / <num>` 或含数学函数）。
pub(super) fn is_ratio(v: &str) -> bool {
    if has_math_fn(v) {
        return true;
    }
    let Some((lhs, rhs)) = v.split_once('/') else {
        return false;
    };
    is_css_number_literal(lhs.trim_end_matches(|c: char| c.is_ascii_whitespace()))
        && is_css_number_literal(rhs.trim_start_matches(|c: char| c.is_ascii_whitespace()))
}
