//! Tailwind CSS 4.3.5 遗留 `theme(path)` 路径解析与默认兼容主题表。
//!
//! 对齐上游 `lib.mjs` 中的 `Re`（点/方括号路径切片）、`Ye`（CSS 变量名映射）、
//! `Dt`/`Oa`/`pn`（用户 `@theme` 覆写优先、遗留兼容默认表优先于 `@theme default`）
//! 与 `chunk-JYLR5UAN.mjs` 钉住的遗留默认主题表。

use crate::candidate::split_top_level;

use super::ThemeLookup;
use super::theme_fn::format_alpha_mix;

/// 遗留 `theme()` 解析出的值形态：仅标量叶节点套用 `/alpha` 透明度混合，
/// 对象根（如 `spacing`、`width`、`transitionDuration`）与数组（如 `fontSize.sm`、`dropShadow.md`、`fontFamily.sans`）
/// 在上游 `Dt` 中不是字符串，扁平化前不套用 `/alpha`。
enum LegacyValue {
    Scalar(String),
    Aggregate(String),
}

impl LegacyValue {
    fn as_str(&self) -> &str {
        match self {
            Self::Scalar(s) | Self::Aggregate(s) => s.as_str(),
        }
    }

    fn into_string(self) -> String {
        match self {
            Self::Scalar(s) | Self::Aggregate(s) => s,
        }
    }
}

/// 按 Tailwind 4.3.5 `theme(path[/alpha])` 语义解析非 `--` 开头的点/方括号路径。
pub(super) fn resolve_legacy_dot_path(theme: &ThemeLookup, path: &str) -> Option<String> {
    let (clean_path, opt_alpha) = match path.rfind('/') {
        Some(idx) => (path[..idx].trim_ascii(), Some(path[idx + 1..].trim_ascii())),
        None => (path.trim_ascii(), None),
    };
    let segments = split_legacy_path(clean_path);
    if segments.is_empty() {
        return None;
    }

    let css_match = lookup_css_var_for_segments(theme, &segments);
    let compat_match = resolve_compat_theme(theme, &segments);

    let resolved = match css_match {
        // 用户显式 `@theme` 覆写（非 default）优先于遗留兼容默认表。
        Some((val, false)) => val,
        // `@theme default` 项让位于遗留兼容默认表（例如 `blur.sm` -> `4px`、`dropShadow.md` -> `0 4px 3px ...`）。
        Some((val, true)) => compat_match.unwrap_or(val),
        None => compat_match?,
    };
    if resolved.as_str().is_empty() {
        return None;
    }

    match (resolved, opt_alpha) {
        (LegacyValue::Scalar(s), Some(alpha)) if !alpha.is_empty() => {
            Some(format_alpha_mix(&s, alpha))
        }
        (val, _) => Some(val.into_string()),
    }
}

/// 对应 Tailwind 4.3.5 `Re(path)`：按顶层 `.` 分段，再把段内 `[...]` 拆为独立段。
fn split_legacy_path(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in split_top_level(path, '.') {
        if !part.contains('[') {
            out.push(part.to_owned());
            continue;
        }
        let mut cursor = 0;
        while let Some(rel_open) = part[cursor..].find('[') {
            let open = cursor + rel_open;
            let Some(rel_close) = part[open..].find(']') else {
                break;
            };
            let close = open + rel_close;
            if open > cursor {
                out.push(part[cursor..open].to_owned());
            }
            out.push(part[open + 1..close].to_owned());
            cursor = close + 1;
        }
        if cursor < part.len() {
            out.push(part[cursor..].to_owned());
        }
    }
    out
}

fn is_valid_css_path_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'%' | b'/' | b'.'))
}

fn camel_to_kebab(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut prev_lower = false;
    for ch in s.chars() {
        if prev_lower && ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
        prev_lower = ch.is_ascii_lowercase();
    }
    out
}

/// 对应 Tailwind 4.3.5 `Ye(segments)`：把遗留路径段映射到 CSS 主题变量名（不含前导 `--`）。
fn segments_to_css_key(segments: &[String]) -> Option<String> {
    let first = segments.first()?.as_str();
    if let Some(default_key) = match first {
        "borderWidth" => Some("border-width"),
        "outlineWidth" => Some("outline-width"),
        "ringColor" => Some("ring-color"),
        "ringWidth" => Some("ring-width"),
        "transitionDuration" => Some("transition-duration"),
        "transitionTimingFunction" => Some("transition-timing-function"),
        _ => None,
    } && segments.get(1).map(String::as_str) == Some("DEFAULT")
    {
        return Some(format!("default-{default_key}"));
    }
    if first == "container" {
        return None;
    }
    if !segments.iter().all(|s| is_valid_css_path_segment(s)) {
        return None;
    }
    let mapped_first = match first {
        "animation" => "animate",
        "aspectRatio" => "aspect",
        "borderRadius" => "radius",
        "boxShadow" => "shadow",
        "colors" => "color",
        "containers" => "container",
        "fontFamily" => "font",
        "fontSize" => "text",
        "letterSpacing" => "tracking",
        "lineHeight" => "leading",
        "maxWidth" => "container",
        "screens" => "breakpoint",
        "transitionTimingFunction" => "ease",
        other => other,
    };
    let len = segments.len();
    let mut parts = Vec::with_capacity(len);
    for (idx, raw) in segments.iter().enumerate() {
        let seg = if idx == 0 { mapped_first } else { raw.as_str() };
        if seg == "DEFAULT" && idx == len - 1 {
            continue;
        }
        if seg == "1" && idx != len - 1 {
            parts.push(String::new());
            continue;
        }
        let replaced = seg.replace('.', "_");
        let final_seg = if idx == 0 || replaced.starts_with('-') || replaced == "lineHeight" {
            camel_to_kebab(&replaced)
        } else {
            replaced
        };
        parts.push(final_seg);
    }
    Some(parts.join("-"))
}

/// 在 CSS `@theme` 变量表中查询路径对应的值形态及是否属于 `@theme default`。
fn lookup_css_var_for_segments(
    theme: &ThemeLookup,
    segments: &[String],
) -> Option<(LegacyValue, bool)> {
    // `fontSize.<key>[0]` 对应 `Oa` 构建的 `[--text-<key>, { lineHeight: ... }]` 第 0 项。
    if segments.len() == 3 && segments[0] == "fontSize" && segments[2] == "0" {
        let var_name = format!("--text-{}", segments[1].replace('.', "_"));
        return theme.get_var(&var_name).map(|v| {
            (
                LegacyValue::Scalar(v.to_owned()),
                theme.is_default(&var_name),
            )
        });
    }
    let css_key = segments_to_css_key(segments)?;
    let var_name = format!("--{css_key}");
    let val = theme.get_var(&var_name)?;
    let is_def = theme.is_default(&var_name);
    let is_aggregate = segments.len() == 1
        || (segments.len() == 2
            && segments[0] == "fontSize"
            && theme.has_subprop_prefix("--text", &segments[1].replace('.', "_")));
    let wrapped = if is_aggregate {
        LegacyValue::Aggregate(val.to_owned())
    } else {
        LegacyValue::Scalar(val.to_owned())
    };
    Some((wrapped, is_def))
}

fn lookup_css_namespace(theme: &ThemeLookup, prefix: &str, rest: &[String]) -> Option<LegacyValue> {
    if rest.is_empty() {
        return theme
            .get_var(prefix)
            .map(|v| LegacyValue::Aggregate(v.to_owned()));
    }
    if rest.len() == 1 && rest[0] == "DEFAULT" {
        return theme
            .get_var(prefix)
            .map(|v| LegacyValue::Scalar(v.to_owned()));
    }
    let tail = rest
        .iter()
        .map(|s| s.replace('.', "_"))
        .collect::<Vec<_>>()
        .join("-");
    theme
        .get_prefix(prefix, &tail)
        .map(|v| LegacyValue::Scalar(v.to_owned()))
}

fn resolve_compat_theme(theme: &ThemeLookup, segments: &[String]) -> Option<LegacyValue> {
    let section = segments.first()?.as_str();
    let rest = &segments[1..];
    match section {
        // `pn`: `colors` 映射到 CSS `--color-*`（不包含 `transparent`/`current`/`inherit`）。
        "colors"
        | "accentColor"
        | "backgroundColor"
        | "boxShadowColor"
        | "caretColor"
        | "fill"
        | "gradientColorStops"
        | "outlineColor"
        | "placeholderColor"
        | "ringOffsetColor"
        | "textColor"
        | "textDecorationColor" => {
            if rest.is_empty() {
                None
            } else {
                lookup_css_namespace(theme, "--color", rest)
            }
        }
        "borderColor" | "divideColor" | "ringColor" => {
            if rest.is_empty() {
                Some(LegacyValue::Aggregate("currentcolor".to_owned()))
            } else if rest.len() == 1 && rest[0] == "DEFAULT" {
                Some(LegacyValue::Scalar("currentcolor".to_owned()))
            } else {
                lookup_css_namespace(theme, "--color", rest)
            }
        }
        "stroke" => {
            if rest.len() == 1 && rest[0] == "none" {
                Some(LegacyValue::Scalar("none".to_owned()))
            } else if rest.is_empty() {
                None
            } else {
                lookup_css_namespace(theme, "--color", rest)
            }
        }
        // `pn.extend`: CSS v4 命名空间优先，未命中回退遗留默认表。
        "animation" => {
            lookup_css_namespace(theme, "--animate", rest).or_else(|| lookup_kv(ANIMATION, rest))
        }
        "aspectRatio" => {
            lookup_css_namespace(theme, "--aspect", rest).or_else(|| lookup_kv(ASPECT_RATIO, rest))
        }
        "borderRadius" => lookup_css_namespace(theme, "--radius", rest)
            .or_else(|| lookup_kv_with_default(BORDER_RADIUS, rest)),
        "boxShadow" => lookup_css_namespace(theme, "--shadow", rest)
            .or_else(|| lookup_kv_with_default(BOX_SHADOW, rest)),
        "fontSize" => resolve_font_size(theme, rest),
        "letterSpacing" => lookup_css_namespace(theme, "--tracking", rest)
            .or_else(|| lookup_kv(LETTER_SPACING, rest)),
        "lineHeight" => {
            lookup_css_namespace(theme, "--leading", rest).or_else(|| lookup_kv(LINE_HEIGHT, rest))
        }
        "maxWidth" => lookup_css_namespace(theme, "--container", rest)
            .or_else(|| lookup_kv(MAX_WIDTH, rest))
            .or_else(|| resolve_spacing_compat(theme, rest)),
        "screens" => {
            lookup_css_namespace(theme, "--breakpoint", rest).or_else(|| lookup_kv(SCREENS, rest))
        }
        // `backdropBlur` 通过 `theme("blur")` 合并了 CSS `--blur-*` 与遗留 `blur`。
        "backdropBlur" => lookup_css_namespace(theme, "--blur", rest)
            .or_else(|| lookup_kv_with_default(BLUR, rest)),
        "blur" => lookup_kv_with_default(BLUR, rest),
        "dropShadow" => resolve_drop_shadow(theme, rest),
        "fontFamily" => resolve_font_family(rest),
        "fontWeight" => lookup_kv(FONT_WEIGHT, rest),
        // Spacing 与所有委托 `theme("spacing")` 的尺寸命名空间。
        "spacing" | "borderSpacing" | "gap" | "padding" | "scrollMargin" | "scrollPadding"
        | "space" | "textIndent" => resolve_spacing_compat(theme, rest),
        "margin" => {
            lookup_kv(&[("auto", "auto")], rest).or_else(|| resolve_spacing_compat(theme, rest))
        }
        "width" => lookup_kv(WIDTH_EXTRA, rest)
            .or_else(|| lookup_kv(FRACTIONS_12, rest))
            .or_else(|| resolve_spacing_compat(theme, rest)),
        "size" => lookup_kv(SIZE_EXTRA, rest)
            .or_else(|| lookup_kv(FRACTIONS_12, rest))
            .or_else(|| resolve_spacing_compat(theme, rest)),
        "flexBasis" => lookup_kv(FLEX_BASIS_EXTRA, rest)
            .or_else(|| lookup_kv(FRACTIONS_12, rest))
            .or_else(|| resolve_spacing_compat(theme, rest)),
        "height" => lookup_kv(HEIGHT_EXTRA, rest)
            .or_else(|| lookup_kv(FRACTIONS_6, rest))
            .or_else(|| resolve_spacing_compat(theme, rest)),
        "inset" => lookup_kv(INSET_EXTRA, rest)
            .or_else(|| lookup_kv(FRACTIONS_4, rest))
            .or_else(|| resolve_spacing_compat(theme, rest)),
        "translate" => lookup_kv(&[("full", "100%")], rest)
            .or_else(|| lookup_kv(FRACTIONS_4, rest))
            .or_else(|| resolve_spacing_compat(theme, rest)),
        "maxHeight" => {
            lookup_kv(MAX_HEIGHT_EXTRA, rest).or_else(|| resolve_spacing_compat(theme, rest))
        }
        "minHeight" => {
            lookup_kv(MIN_HEIGHT_EXTRA, rest).or_else(|| resolve_spacing_compat(theme, rest))
        }
        "minWidth" => {
            lookup_kv(MIN_WIDTH_EXTRA, rest).or_else(|| resolve_spacing_compat(theme, rest))
        }
        // 其余遗留静态/别名表。
        "aria" => lookup_kv(ARIA, rest),
        "backgroundImage" => lookup_kv(BACKGROUND_IMAGE, rest),
        "backgroundPosition" | "objectPosition" => lookup_kv(POSITIONS, rest),
        "backgroundSize" => lookup_kv(BACKGROUND_SIZE, rest),
        "borderWidth" | "divideWidth" => lookup_kv_with_default(BORDER_WIDTH, rest),
        "brightness" | "backdropBrightness" => lookup_kv(BRIGHTNESS, rest),
        "columns" => lookup_kv(COLUMNS, rest),
        "content" | "listStyleImage" => lookup_kv(&[("none", "none")], rest),
        "contrast" | "backdropContrast" => lookup_kv(CONTRAST, rest),
        "cursor" => lookup_kv(CURSOR, rest),
        "flex" => lookup_kv(FLEX, rest),
        "flexGrow" | "flexShrink" => lookup_kv_with_default(FLEX_GROW_SHRINK, rest),
        "gradientColorStopPositions" => {
            lookup_gradient_stop_position(rest).map(LegacyValue::Scalar)
        }
        "grayscale" | "backdropGrayscale" | "invert" | "backdropInvert" | "sepia"
        | "backdropSepia" => lookup_kv_with_default(UNIT_FILTER_DEFAULT_100, rest),
        "gridAutoColumns" | "gridAutoRows" => lookup_kv(GRID_AUTO, rest),
        "gridColumn" | "gridRow" => lookup_grid_span(rest).map(LegacyValue::Scalar),
        "gridColumnEnd" | "gridColumnStart" | "gridRowEnd" | "gridRowStart" => {
            lookup_grid_line(rest).map(LegacyValue::Scalar)
        }
        "gridTemplateColumns" | "gridTemplateRows" => {
            lookup_grid_template(rest).map(LegacyValue::Scalar)
        }
        "hueRotate" | "backdropHueRotate" => lookup_kv(HUE_ROTATE, rest),
        "lineClamp" => lookup_int_identity(rest, 1, 6).map(LegacyValue::Scalar),
        "listStyleType" => lookup_kv(LIST_STYLE_TYPE, rest),
        "opacity" | "backdropOpacity" | "backgroundOpacity" | "borderOpacity" | "divideOpacity"
        | "placeholderOpacity" | "textOpacity" => lookup_kv(OPACITY, rest),
        "ringOpacity" => {
            if rest.is_empty() {
                Some(LegacyValue::Aggregate("0.5".to_owned()))
            } else if rest.len() == 1 && rest[0] == "DEFAULT" {
                Some(LegacyValue::Scalar("0.5".to_owned()))
            } else {
                lookup_kv(OPACITY, rest)
            }
        }
        "order" => lookup_kv(ORDER, rest)
            .or_else(|| lookup_int_identity(rest, 1, 12).map(LegacyValue::Scalar)),
        "outlineOffset" | "outlineWidth" | "ringOffsetWidth" => lookup_kv(OUTLINE_WIDTH, rest),
        "ringWidth" => lookup_kv_with_default(RING_WIDTH, rest),
        "rotate" => lookup_kv(ROTATE, rest),
        "saturate" | "backdropSaturate" => lookup_kv(SATURATE, rest),
        "scale" => lookup_kv(SCALE, rest),
        "skew" => lookup_kv(SKEW, rest),
        "strokeWidth" => lookup_int_identity(rest, 0, 2).map(LegacyValue::Scalar),
        "textDecorationThickness" => lookup_kv(TEXT_DECORATION_THICKNESS, rest),
        "textUnderlineOffset" => lookup_kv(TEXT_UNDERLINE_OFFSET, rest),
        "transformOrigin" => lookup_kv(TRANSFORM_ORIGIN, rest),
        "transitionDelay" => lookup_kv(TRANSITION_DELAY, rest),
        "transitionDuration" => {
            if rest.is_empty() {
                theme
                    .get_var("--default-transition-duration")
                    .filter(|v| !v.is_empty())
                    .map(|v| LegacyValue::Aggregate(v.to_owned()))
            } else if rest.len() == 1 && rest[0] == "DEFAULT" {
                theme
                    .get_var("--default-transition-duration")
                    .filter(|v| !v.is_empty())
                    .map(|v| LegacyValue::Scalar(v.to_owned()))
            } else {
                lookup_kv(TRANSITION_DELAY, rest)
            }
        }
        "transitionProperty" => lookup_kv_with_default(TRANSITION_PROPERTY, rest),
        "transitionTimingFunction" => {
            if rest.is_empty() {
                theme
                    .get_var("--default-transition-timing-function")
                    .filter(|v| !v.is_empty())
                    .map(|v| LegacyValue::Aggregate(v.to_owned()))
            } else if rest.len() == 1 && rest[0] == "DEFAULT" {
                theme
                    .get_var("--default-transition-timing-function")
                    .filter(|v| !v.is_empty())
                    .map(|v| LegacyValue::Scalar(v.to_owned()))
            } else {
                lookup_kv(TRANSITION_TIMING_FUNCTION, rest)
            }
        }
        "willChange" => lookup_kv(WILL_CHANGE, rest),
        "zIndex" => lookup_kv(Z_INDEX, rest),
        _ => None,
    }
}

fn resolve_spacing_compat(theme: &ThemeLookup, rest: &[String]) -> Option<LegacyValue> {
    if rest.is_empty() {
        return theme
            .get_var("--spacing")
            .filter(|v| !v.is_empty())
            .map(|v| LegacyValue::Aggregate(v.to_owned()));
    }
    if rest.len() == 1 && rest[0] == "DEFAULT" {
        return theme
            .get_var("--spacing")
            .filter(|v| !v.is_empty())
            .map(|v| LegacyValue::Scalar(v.to_owned()));
    }
    let key = rest.join("-");
    let css_name = format!("--spacing-{}", key.replace('.', "_"));
    if let Some(val) = theme.get_var(&css_name)
        && !theme.is_default(&css_name)
    {
        return Some(LegacyValue::Scalar(val.to_owned()));
    }
    lookup_kv(SPACING, rest)
}

fn resolve_font_size(theme: &ThemeLookup, rest: &[String]) -> Option<LegacyValue> {
    if rest.is_empty() {
        return None;
    }
    let key = &rest[0];
    let norm_key = key.replace('.', "_");
    match rest.len() {
        1 => {
            let val = theme
                .get_prefix("--text", &norm_key)
                .map(str::to_owned)
                .or_else(|| {
                    FONT_SIZE
                        .iter()
                        .find(|&&(k, _, _)| k == key)
                        .map(|t| t.1.to_owned())
                })?;
            let is_tuple = FONT_SIZE.iter().any(|&(k, _, _)| k == key)
                || theme.has_subprop_prefix("--text", &norm_key);
            Some(if is_tuple {
                LegacyValue::Aggregate(val)
            } else {
                LegacyValue::Scalar(val)
            })
        }
        2 if rest[1] == "0" => theme
            .get_prefix("--text", &norm_key)
            .map(|v| LegacyValue::Scalar(v.to_owned()))
            .or_else(|| {
                FONT_SIZE
                    .iter()
                    .find(|&&(k, _, _)| k == key)
                    .map(|t| LegacyValue::Scalar(t.1.to_owned()))
            }),
        3 if rest[1] == "1" => {
            let subprop = camel_to_kebab(&rest[2]);
            theme
                .get_var(&format!("--text-{norm_key}--{subprop}"))
                .map(|v| LegacyValue::Scalar(v.to_owned()))
                .or_else(|| {
                    (rest[2] == "lineHeight")
                        .then(|| {
                            FONT_SIZE
                                .iter()
                                .find(|&&(k, _, _)| k == key)
                                .map(|t| LegacyValue::Scalar(t.2.to_owned()))
                        })
                        .flatten()
                })
        }
        _ => None,
    }
}

fn resolve_drop_shadow(theme: &ThemeLookup, rest: &[String]) -> Option<LegacyValue> {
    if rest.is_empty() {
        if let Some(raw) = theme.get_var("--drop-shadow") {
            return (!raw.is_empty()).then(|| LegacyValue::Aggregate(raw.to_owned()));
        }
        return Some(LegacyValue::Aggregate(
            "0 1px 2px rgb(0 0 0 / 0.1)".to_owned(),
        ));
    }
    let key = rest[0].as_str();
    let pair = DROP_SHADOW.iter().find(|&&(k, _, _)| k == key)?;
    match rest.len() {
        1 => Some(if pair.2.is_some() {
            LegacyValue::Aggregate(pair.1.to_owned())
        } else {
            LegacyValue::Scalar(pair.1.to_owned())
        }),
        2 if rest[1] == "0" => Some(LegacyValue::Scalar(pair.1.to_owned())),
        2 if rest[1] == "1" => pair.2.map(|s| LegacyValue::Scalar(s.to_owned())),
        _ => None,
    }
}

fn resolve_font_family(rest: &[String]) -> Option<LegacyValue> {
    let key = rest.first()?.as_str();
    let stack = FONT_FAMILY
        .iter()
        .find(|&&(k, _)| k == key)
        .map(|&(_, s)| s)?;
    match rest.len() {
        1 => Some(LegacyValue::Aggregate(stack.join(", "))),
        2 => {
            let idx: usize = rest[1].parse().ok()?;
            (idx.to_string() == rest[1])
                .then(|| stack.get(idx).map(|s| LegacyValue::Scalar((*s).to_owned())))
                .flatten()
        }
        _ => None,
    }
}

fn lookup_kv(table: &[(&str, &str)], rest: &[String]) -> Option<LegacyValue> {
    if rest.is_empty() {
        return None;
    }
    let joined = rest.join("-");
    table
        .iter()
        .find(|&&(k, _)| k == joined)
        .map(|&(_, v)| LegacyValue::Scalar(v.to_owned()))
}

fn lookup_kv_with_default(table: &[(&str, &str)], rest: &[String]) -> Option<LegacyValue> {
    if rest.is_empty() {
        return table
            .iter()
            .find(|&&(k, _)| k == "DEFAULT")
            .map(|&(_, v)| LegacyValue::Aggregate(v.to_owned()));
    }
    lookup_kv(table, rest)
}

fn lookup_int_identity(rest: &[String], min: u32, max: u32) -> Option<String> {
    if rest.len() != 1 {
        return None;
    }
    let n: u32 = rest[0].parse().ok()?;
    (n >= min && n <= max && n.to_string() == rest[0]).then(|| rest[0].clone())
}

fn lookup_gradient_stop_position(rest: &[String]) -> Option<String> {
    if rest.len() != 1 {
        return None;
    }
    let num_str = rest[0].strip_suffix('%')?;
    let n: u32 = num_str.parse().ok()?;
    (n <= 100 && n.is_multiple_of(5) && n.to_string() == num_str).then(|| rest[0].clone())
}

fn lookup_grid_span(rest: &[String]) -> Option<String> {
    let key = rest.join("-");
    if key == "auto" {
        return Some("auto".to_owned());
    }
    if key == "span-full" {
        return Some("1 / -1".to_owned());
    }
    let n_str = key.strip_prefix("span-")?;
    let n: u32 = n_str.parse().ok()?;
    ((1..=12).contains(&n) && n.to_string() == n_str).then(|| format!("span {n} / span {n}"))
}

fn lookup_grid_line(rest: &[String]) -> Option<String> {
    if rest.len() != 1 {
        return None;
    }
    if rest[0] == "auto" {
        return Some("auto".to_owned());
    }
    lookup_int_identity(rest, 1, 13)
}

fn lookup_grid_template(rest: &[String]) -> Option<String> {
    if rest.len() != 1 {
        return None;
    }
    match rest[0].as_str() {
        "none" => Some("none".to_owned()),
        "subgrid" => Some("subgrid".to_owned()),
        s => {
            let n: u32 = s.parse().ok()?;
            ((1..=12).contains(&n) && n.to_string() == s)
                .then(|| format!("repeat({n}, minmax(0, 1fr))"))
        }
    }
}

const SPACING: &[(&str, &str)] = &[
    ("px", "1px"),
    ("0", "0px"),
    ("0.5", "0.125rem"),
    ("1", "0.25rem"),
    ("1.5", "0.375rem"),
    ("2", "0.5rem"),
    ("2.5", "0.625rem"),
    ("3", "0.75rem"),
    ("3.5", "0.875rem"),
    ("4", "1rem"),
    ("5", "1.25rem"),
    ("6", "1.5rem"),
    ("7", "1.75rem"),
    ("8", "2rem"),
    ("9", "2.25rem"),
    ("10", "2.5rem"),
    ("11", "2.75rem"),
    ("12", "3rem"),
    ("14", "3.5rem"),
    ("16", "4rem"),
    ("20", "5rem"),
    ("24", "6rem"),
    ("28", "7rem"),
    ("32", "8rem"),
    ("36", "9rem"),
    ("40", "10rem"),
    ("44", "11rem"),
    ("48", "12rem"),
    ("52", "13rem"),
    ("56", "14rem"),
    ("60", "15rem"),
    ("64", "16rem"),
    ("72", "18rem"),
    ("80", "20rem"),
    ("96", "24rem"),
];

const ANIMATION: &[(&str, &str)] = &[
    ("none", "none"),
    ("spin", "spin 1s linear infinite"),
    ("ping", "ping 1s cubic-bezier(0, 0, 0.2, 1) infinite"),
    ("pulse", "pulse 2s cubic-bezier(0.4, 0, 0.6, 1) infinite"),
    ("bounce", "bounce 1s infinite"),
];

const ARIA: &[(&str, &str)] = &[
    ("busy", "busy=\"true\""),
    ("checked", "checked=\"true\""),
    ("disabled", "disabled=\"true\""),
    ("expanded", "expanded=\"true\""),
    ("hidden", "hidden=\"true\""),
    ("pressed", "pressed=\"true\""),
    ("readonly", "readonly=\"true\""),
    ("required", "required=\"true\""),
    ("selected", "selected=\"true\""),
];

const ASPECT_RATIO: &[(&str, &str)] = &[("auto", "auto"), ("square", "1 / 1"), ("video", "16 / 9")];

const BACKGROUND_IMAGE: &[(&str, &str)] = &[
    ("none", "none"),
    (
        "gradient-to-t",
        "linear-gradient(to top, var(--tw-gradient-stops))",
    ),
    (
        "gradient-to-tr",
        "linear-gradient(to top right, var(--tw-gradient-stops))",
    ),
    (
        "gradient-to-r",
        "linear-gradient(to right, var(--tw-gradient-stops))",
    ),
    (
        "gradient-to-br",
        "linear-gradient(to bottom right, var(--tw-gradient-stops))",
    ),
    (
        "gradient-to-b",
        "linear-gradient(to bottom, var(--tw-gradient-stops))",
    ),
    (
        "gradient-to-bl",
        "linear-gradient(to bottom left, var(--tw-gradient-stops))",
    ),
    (
        "gradient-to-l",
        "linear-gradient(to left, var(--tw-gradient-stops))",
    ),
    (
        "gradient-to-tl",
        "linear-gradient(to top left, var(--tw-gradient-stops))",
    ),
];

const POSITIONS: &[(&str, &str)] = &[
    ("bottom", "bottom"),
    ("center", "center"),
    ("left", "left"),
    ("left-bottom", "left bottom"),
    ("left-top", "left top"),
    ("right", "right"),
    ("right-bottom", "right bottom"),
    ("right-top", "right top"),
    ("top", "top"),
];

const BACKGROUND_SIZE: &[(&str, &str)] =
    &[("auto", "auto"), ("cover", "cover"), ("contain", "contain")];

const BLUR: &[(&str, &str)] = &[
    ("0", "0"),
    ("none", ""),
    ("sm", "4px"),
    ("DEFAULT", "8px"),
    ("md", "12px"),
    ("lg", "16px"),
    ("xl", "24px"),
    ("2xl", "40px"),
    ("3xl", "64px"),
];

const BORDER_RADIUS: &[(&str, &str)] = &[
    ("none", "0px"),
    ("sm", "0.125rem"),
    ("DEFAULT", "0.25rem"),
    ("md", "0.375rem"),
    ("lg", "0.5rem"),
    ("xl", "0.75rem"),
    ("2xl", "1rem"),
    ("3xl", "1.5rem"),
    ("full", "9999px"),
];

const BORDER_WIDTH: &[(&str, &str)] = &[
    ("DEFAULT", "1px"),
    ("0", "0px"),
    ("2", "2px"),
    ("4", "4px"),
    ("8", "8px"),
];

const BOX_SHADOW: &[(&str, &str)] = &[
    ("sm", "0 1px 2px 0 rgb(0 0 0 / 0.05)"),
    (
        "DEFAULT",
        "0 1px 3px 0 rgb(0 0 0 / 0.1), 0 1px 2px -1px rgb(0 0 0 / 0.1)",
    ),
    (
        "md",
        "0 4px 6px -1px rgb(0 0 0 / 0.1), 0 2px 4px -2px rgb(0 0 0 / 0.1)",
    ),
    (
        "lg",
        "0 10px 15px -3px rgb(0 0 0 / 0.1), 0 4px 6px -4px rgb(0 0 0 / 0.1)",
    ),
    (
        "xl",
        "0 20px 25px -5px rgb(0 0 0 / 0.1), 0 8px 10px -6px rgb(0 0 0 / 0.1)",
    ),
    ("2xl", "0 25px 50px -12px rgb(0 0 0 / 0.25)"),
    ("inner", "inset 0 2px 4px 0 rgb(0 0 0 / 0.05)"),
    ("none", "none"),
];

const BRIGHTNESS: &[(&str, &str)] = &[
    ("0", "0"),
    ("50", ".5"),
    ("75", ".75"),
    ("90", ".9"),
    ("95", ".95"),
    ("100", "1"),
    ("105", "1.05"),
    ("110", "1.1"),
    ("125", "1.25"),
    ("150", "1.5"),
    ("200", "2"),
];

const COLUMNS: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("1", "1"),
    ("2", "2"),
    ("3", "3"),
    ("4", "4"),
    ("5", "5"),
    ("6", "6"),
    ("7", "7"),
    ("8", "8"),
    ("9", "9"),
    ("10", "10"),
    ("11", "11"),
    ("12", "12"),
    ("3xs", "16rem"),
    ("2xs", "18rem"),
    ("xs", "20rem"),
    ("sm", "24rem"),
    ("md", "28rem"),
    ("lg", "32rem"),
    ("xl", "36rem"),
    ("2xl", "42rem"),
    ("3xl", "48rem"),
    ("4xl", "56rem"),
    ("5xl", "64rem"),
    ("6xl", "72rem"),
    ("7xl", "80rem"),
];

const CONTRAST: &[(&str, &str)] = &[
    ("0", "0"),
    ("50", ".5"),
    ("75", ".75"),
    ("100", "1"),
    ("125", "1.25"),
    ("150", "1.5"),
    ("200", "2"),
];

const CURSOR: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("default", "default"),
    ("pointer", "pointer"),
    ("wait", "wait"),
    ("text", "text"),
    ("move", "move"),
    ("help", "help"),
    ("not-allowed", "not-allowed"),
    ("none", "none"),
    ("context-menu", "context-menu"),
    ("progress", "progress"),
    ("cell", "cell"),
    ("crosshair", "crosshair"),
    ("vertical-text", "vertical-text"),
    ("alias", "alias"),
    ("copy", "copy"),
    ("no-drop", "no-drop"),
    ("grab", "grab"),
    ("grabbing", "grabbing"),
    ("all-scroll", "all-scroll"),
    ("col-resize", "col-resize"),
    ("row-resize", "row-resize"),
    ("n-resize", "n-resize"),
    ("e-resize", "e-resize"),
    ("s-resize", "s-resize"),
    ("w-resize", "w-resize"),
    ("ne-resize", "ne-resize"),
    ("nw-resize", "nw-resize"),
    ("se-resize", "se-resize"),
    ("sw-resize", "sw-resize"),
    ("ew-resize", "ew-resize"),
    ("ns-resize", "ns-resize"),
    ("nesw-resize", "nesw-resize"),
    ("nwse-resize", "nwse-resize"),
    ("zoom-in", "zoom-in"),
    ("zoom-out", "zoom-out"),
];

const DROP_SHADOW: &[(&str, &str, Option<&str>)] = &[
    ("sm", "0 1px 1px rgb(0 0 0 / 0.05)", None),
    (
        "DEFAULT",
        "0 1px 2px rgb(0 0 0 / 0.1)",
        Some("0 1px 1px rgb(0 0 0 / 0.06)"),
    ),
    (
        "md",
        "0 4px 3px rgb(0 0 0 / 0.07)",
        Some("0 2px 2px rgb(0 0 0 / 0.06)"),
    ),
    (
        "lg",
        "0 10px 8px rgb(0 0 0 / 0.04)",
        Some("0 4px 3px rgb(0 0 0 / 0.1)"),
    ),
    (
        "xl",
        "0 20px 13px rgb(0 0 0 / 0.03)",
        Some("0 8px 5px rgb(0 0 0 / 0.08)"),
    ),
    ("2xl", "0 25px 25px rgb(0 0 0 / 0.15)", None),
    ("none", "0 0 #0000", None),
];

const FLEX: &[(&str, &str)] = &[
    ("1", "1 1 0%"),
    ("auto", "1 1 auto"),
    ("initial", "0 1 auto"),
    ("none", "none"),
];

const FLEX_GROW_SHRINK: &[(&str, &str)] = &[("0", "0"), ("DEFAULT", "1")];

const FONT_FAMILY: &[(&str, &[&str])] = &[
    (
        "sans",
        &[
            "-apple-system",
            "BlinkMacSystemFont",
            "\"Segoe UI\"",
            "Roboto",
            "\"Helvetica Neue\"",
            "\"Noto Sans\"",
            "Arial",
            "sans-serif",
            "\"Apple Color Emoji\"",
            "\"Segoe UI Emoji\"",
            "\"Segoe UI Symbol\"",
            "\"Noto Color Emoji\"",
        ],
    ),
    (
        "serif",
        &[
            "ui-serif",
            "Georgia",
            "Cambria",
            "\"Times New Roman\"",
            "Times",
            "serif",
        ],
    ),
    (
        "mono",
        &[
            "ui-monospace",
            "SFMono-Regular",
            "Menlo",
            "Monaco",
            "Consolas",
            "\"Liberation Mono\"",
            "\"Courier New\"",
            "monospace",
        ],
    ),
];

const FONT_SIZE: &[(&str, &str, &str)] = &[
    ("xs", "0.75rem", "1rem"),
    ("sm", "0.875rem", "1.25rem"),
    ("base", "1rem", "1.5rem"),
    ("lg", "1.125rem", "1.75rem"),
    ("xl", "1.25rem", "1.75rem"),
    ("2xl", "1.5rem", "2rem"),
    ("3xl", "1.875rem", "2.25rem"),
    ("4xl", "2.25rem", "2.5rem"),
    ("5xl", "3rem", "1"),
    ("6xl", "3.75rem", "1"),
    ("7xl", "4.5rem", "1"),
    ("8xl", "6rem", "1"),
    ("9xl", "8rem", "1"),
];

const FONT_WEIGHT: &[(&str, &str)] = &[
    ("thin", "100"),
    ("extralight", "200"),
    ("light", "300"),
    ("normal", "400"),
    ("medium", "500"),
    ("semibold", "600"),
    ("bold", "700"),
    ("extrabold", "800"),
    ("black", "900"),
];

const FRACTIONS_4: &[(&str, &str)] = &[
    ("1/2", "50%"),
    ("1/3", "33.333333%"),
    ("2/3", "66.666667%"),
    ("1/4", "25%"),
    ("2/4", "50%"),
    ("3/4", "75%"),
];

const FRACTIONS_6: &[(&str, &str)] = &[
    ("1/2", "50%"),
    ("1/3", "33.333333%"),
    ("2/3", "66.666667%"),
    ("1/4", "25%"),
    ("2/4", "50%"),
    ("3/4", "75%"),
    ("1/5", "20%"),
    ("2/5", "40%"),
    ("3/5", "60%"),
    ("4/5", "80%"),
    ("1/6", "16.666667%"),
    ("2/6", "33.333333%"),
    ("3/6", "50%"),
    ("4/6", "66.666667%"),
    ("5/6", "83.333333%"),
];

const FRACTIONS_12: &[(&str, &str)] = &[
    ("1/2", "50%"),
    ("1/3", "33.333333%"),
    ("2/3", "66.666667%"),
    ("1/4", "25%"),
    ("2/4", "50%"),
    ("3/4", "75%"),
    ("1/5", "20%"),
    ("2/5", "40%"),
    ("3/5", "60%"),
    ("4/5", "80%"),
    ("1/6", "16.666667%"),
    ("2/6", "33.333333%"),
    ("3/6", "50%"),
    ("4/6", "66.666667%"),
    ("5/6", "83.333333%"),
    ("1/12", "8.333333%"),
    ("2/12", "16.666667%"),
    ("3/12", "25%"),
    ("4/12", "33.333333%"),
    ("5/12", "41.666667%"),
    ("6/12", "50%"),
    ("7/12", "58.333333%"),
    ("8/12", "66.666667%"),
    ("9/12", "75%"),
    ("10/12", "83.333333%"),
    ("11/12", "91.666667%"),
];

const FLEX_BASIS_EXTRA: &[(&str, &str)] = &[("auto", "auto"), ("full", "100%")];

const INSET_EXTRA: &[(&str, &str)] = &[("auto", "auto"), ("full", "100%")];

const SIZE_EXTRA: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("full", "100%"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fit", "fit-content"),
];

const WIDTH_EXTRA: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("full", "100%"),
    ("screen", "100vw"),
    ("svw", "100svw"),
    ("lvw", "100lvw"),
    ("dvw", "100dvw"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fit", "fit-content"),
];

const HEIGHT_EXTRA: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("full", "100%"),
    ("screen", "100vh"),
    ("svh", "100svh"),
    ("lvh", "100lvh"),
    ("dvh", "100dvh"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fit", "fit-content"),
];

const MAX_HEIGHT_EXTRA: &[(&str, &str)] = &[
    ("none", "none"),
    ("full", "100%"),
    ("screen", "100vh"),
    ("svh", "100svh"),
    ("lvh", "100lvh"),
    ("dvh", "100dvh"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fit", "fit-content"),
];

const MIN_HEIGHT_EXTRA: &[(&str, &str)] = &[
    ("full", "100%"),
    ("screen", "100vh"),
    ("svh", "100svh"),
    ("lvh", "100lvh"),
    ("dvh", "100dvh"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fit", "fit-content"),
];

const MIN_WIDTH_EXTRA: &[(&str, &str)] = &[
    ("full", "100%"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fit", "fit-content"),
];

const MAX_WIDTH: &[(&str, &str)] = &[
    ("none", "none"),
    ("xs", "20rem"),
    ("sm", "24rem"),
    ("md", "28rem"),
    ("lg", "32rem"),
    ("xl", "36rem"),
    ("2xl", "42rem"),
    ("3xl", "48rem"),
    ("4xl", "56rem"),
    ("5xl", "64rem"),
    ("6xl", "72rem"),
    ("7xl", "80rem"),
    ("full", "100%"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fit", "fit-content"),
    ("prose", "65ch"),
];

const UNIT_FILTER_DEFAULT_100: &[(&str, &str)] = &[("0", "0"), ("DEFAULT", "100%")];

const GRID_AUTO: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("min", "min-content"),
    ("max", "max-content"),
    ("fr", "minmax(0, 1fr)"),
];

const HUE_ROTATE: &[(&str, &str)] = &[
    ("0", "0deg"),
    ("15", "15deg"),
    ("30", "30deg"),
    ("60", "60deg"),
    ("90", "90deg"),
    ("180", "180deg"),
];

const LETTER_SPACING: &[(&str, &str)] = &[
    ("tighter", "-0.05em"),
    ("tight", "-0.025em"),
    ("normal", "0em"),
    ("wide", "0.025em"),
    ("wider", "0.05em"),
    ("widest", "0.1em"),
];

const LINE_HEIGHT: &[(&str, &str)] = &[
    ("none", "1"),
    ("tight", "1.25"),
    ("snug", "1.375"),
    ("normal", "1.5"),
    ("relaxed", "1.625"),
    ("loose", "2"),
    ("3", ".75rem"),
    ("4", "1rem"),
    ("5", "1.25rem"),
    ("6", "1.5rem"),
    ("7", "1.75rem"),
    ("8", "2rem"),
    ("9", "2.25rem"),
    ("10", "2.5rem"),
];

const LIST_STYLE_TYPE: &[(&str, &str)] =
    &[("none", "none"), ("disc", "disc"), ("decimal", "decimal")];

const OPACITY: &[(&str, &str)] = &[
    ("0", "0"),
    ("5", "0.05"),
    ("10", "0.1"),
    ("15", "0.15"),
    ("20", "0.2"),
    ("25", "0.25"),
    ("30", "0.3"),
    ("35", "0.35"),
    ("40", "0.4"),
    ("45", "0.45"),
    ("50", "0.5"),
    ("55", "0.55"),
    ("60", "0.6"),
    ("65", "0.65"),
    ("70", "0.7"),
    ("75", "0.75"),
    ("80", "0.8"),
    ("85", "0.85"),
    ("90", "0.9"),
    ("95", "0.95"),
    ("100", "1"),
];

const ORDER: &[(&str, &str)] = &[("first", "-9999"), ("last", "9999"), ("none", "0")];

const OUTLINE_WIDTH: &[(&str, &str)] = &[
    ("0", "0px"),
    ("1", "1px"),
    ("2", "2px"),
    ("4", "4px"),
    ("8", "8px"),
];

const RING_WIDTH: &[(&str, &str)] = &[
    ("DEFAULT", "3px"),
    ("0", "0px"),
    ("1", "1px"),
    ("2", "2px"),
    ("4", "4px"),
    ("8", "8px"),
];

const ROTATE: &[(&str, &str)] = &[
    ("0", "0deg"),
    ("1", "1deg"),
    ("2", "2deg"),
    ("3", "3deg"),
    ("6", "6deg"),
    ("12", "12deg"),
    ("45", "45deg"),
    ("90", "90deg"),
    ("180", "180deg"),
];

const SATURATE: &[(&str, &str)] = &[
    ("0", "0"),
    ("50", ".5"),
    ("100", "1"),
    ("150", "1.5"),
    ("200", "2"),
];

const SCALE: &[(&str, &str)] = &[
    ("0", "0"),
    ("50", ".5"),
    ("75", ".75"),
    ("90", ".9"),
    ("95", ".95"),
    ("100", "1"),
    ("105", "1.05"),
    ("110", "1.1"),
    ("125", "1.25"),
    ("150", "1.5"),
];

const SCREENS: &[(&str, &str)] = &[
    ("sm", "40rem"),
    ("md", "48rem"),
    ("lg", "64rem"),
    ("xl", "80rem"),
    ("2xl", "96rem"),
];

const SKEW: &[(&str, &str)] = &[
    ("0", "0deg"),
    ("1", "1deg"),
    ("2", "2deg"),
    ("3", "3deg"),
    ("6", "6deg"),
    ("12", "12deg"),
];

const TEXT_DECORATION_THICKNESS: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("from-font", "from-font"),
    ("0", "0px"),
    ("1", "1px"),
    ("2", "2px"),
    ("4", "4px"),
    ("8", "8px"),
];

const TEXT_UNDERLINE_OFFSET: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("0", "0px"),
    ("1", "1px"),
    ("2", "2px"),
    ("4", "4px"),
    ("8", "8px"),
];

const TRANSFORM_ORIGIN: &[(&str, &str)] = &[
    ("center", "center"),
    ("top", "top"),
    ("top-right", "top right"),
    ("right", "right"),
    ("bottom-right", "bottom right"),
    ("bottom", "bottom"),
    ("bottom-left", "bottom left"),
    ("left", "left"),
    ("top-left", "top left"),
];

const TRANSITION_DELAY: &[(&str, &str)] = &[
    ("0", "0s"),
    ("75", "75ms"),
    ("100", "100ms"),
    ("150", "150ms"),
    ("200", "200ms"),
    ("300", "300ms"),
    ("500", "500ms"),
    ("700", "700ms"),
    ("1000", "1000ms"),
];

const TRANSITION_PROPERTY: &[(&str, &str)] = &[
    ("none", "none"),
    ("all", "all"),
    (
        "DEFAULT",
        "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, opacity, box-shadow, transform, filter, backdrop-filter",
    ),
    (
        "colors",
        "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke",
    ),
    ("opacity", "opacity"),
    ("shadow", "box-shadow"),
    ("transform", "transform"),
];

const TRANSITION_TIMING_FUNCTION: &[(&str, &str)] = &[
    ("DEFAULT", "cubic-bezier(0.4, 0, 0.2, 1)"),
    ("linear", "linear"),
    ("in", "cubic-bezier(0.4, 0, 1, 1)"),
    ("out", "cubic-bezier(0, 0, 0.2, 1)"),
    ("in-out", "cubic-bezier(0.4, 0, 0.2, 1)"),
];

const WILL_CHANGE: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("scroll", "scroll-position"),
    ("contents", "contents"),
    ("transform", "transform"),
];

const Z_INDEX: &[(&str, &str)] = &[
    ("auto", "auto"),
    ("0", "0"),
    ("10", "10"),
    ("20", "20"),
    ("30", "30"),
    ("40", "40"),
    ("50", "50"),
];
