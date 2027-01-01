//! 无解析器轻量静态 CSS 值解析器（供纯静态模式下的 `InlineDecl::parse_single_property`、
//! `Theme::set_custom_var`、临时自定义属性与关键帧颜色插值共用）。
//!
//! 仅接受良构、无 `;`/`{`/`}`/未闭合分组/转义注入的静态 CSS 值（标量、单位、颜色、
//! `rgb`/`hsl`/`oklch`/`color-mix`、`calc`/`min`/`max`/`clamp`、`var()`、常用变换/缓动函数、
//! 关键字及空格/逗号列表）；超范围或畸形语法严格 fail-closed 返回 `None`。

use zenui_css_ir::value::{
    CalcConst, CalcExpr, ColorMixStop, ColorSpace, CssColor, CssValue, CssWideKeyword,
    HueInterpolationMethod, ListSeparator, SystemColor, Unit, lookup_named_color_index,
    named_color_by_index,
};
use zenui_css_ir::value_calc_type::infer_calc_dim_type;

use super::property::{MAX_INTERNED_NAME_BYTES, PropertyId};
use super::value::MAX_INTERNED_VALUE_BYTES;

/// 检验简单声明值串是否无顶层 `;`、`{`、`}`、`!`、NUL 与未闭合括号/引号。
pub(crate) fn is_safe_static_value_syntax(raw: &str) -> bool {
    if raw.len() > MAX_INTERNED_VALUE_BYTES || raw.contains('\0') {
        return false;
    }
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<u8> = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'"' | b'\'' => {
                let quote = b;
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' || matches!(bytes[i], b'\n' | b'\r' | 0x0C) {
                        return false;
                    }
                    if bytes[i] == quote {
                        closed = true;
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return false;
                }
                continue;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => return false,
            b'\\' => return false,
            b';' | b'{' | b'}' | b'!' if stack.is_empty() => return false,
            b'(' => {
                if stack.len() >= 16 {
                    return false;
                }
                stack.push(b')');
            }
            b'[' => {
                if stack.len() >= 16 {
                    return false;
                }
                stack.push(b']');
            }
            b')' | b']' if stack.pop() != Some(b) => return false,
            b')' | b']' => {}
            _ => {}
        }
        i += 1;
    }
    stack.is_empty()
}

/// 将静态 CSS 值文本解析为 [`CssValue`]（支持单值、颜色函数、`calc`/`min`/`max`/`clamp`、`var()` 与空格/逗号列表）。
pub(crate) fn parse_static_css_value(raw: &str) -> Option<CssValue> {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty() {
        return Some(CssValue::Empty);
    }
    if !is_safe_static_value_syntax(trimmed) {
        return None;
    }
    parse_static_value_depth(trimmed, 0)
}

fn parse_static_value_depth(trimmed: &str, depth: usize) -> Option<CssValue> {
    if depth > 12 {
        return None;
    }
    if trimmed.is_empty() {
        return Some(CssValue::Empty);
    }
    let comma_parts = split_top_level_commas(trimmed)?;
    if comma_parts.len() == 1 {
        return parse_static_space_list(comma_parts[0], depth);
    }
    let mut items = Vec::with_capacity(comma_parts.len());
    for seg in comma_parts {
        let seg = seg.trim_ascii();
        if seg.is_empty() {
            return None;
        }
        items.push(parse_static_space_list(seg, depth)?);
    }
    Some(CssValue::List {
        separator: ListSeparator::Comma,
        items,
    })
}

fn parse_static_space_list(input: &str, depth: usize) -> Option<CssValue> {
    let parts = split_top_level_space(input.trim_ascii())?;
    if parts.is_empty() {
        return Some(CssValue::Empty);
    }
    if parts.len() == 1 {
        return parse_static_atom(parts[0], depth);
    }
    let mut items = Vec::with_capacity(parts.len());
    for part in parts {
        items.push(parse_static_atom(part, depth)?);
    }
    Some(CssValue::List {
        separator: ListSeparator::Space,
        items,
    })
}

/// 按顶层（括号深度 0、非引号内）逗号切分切片。
fn split_top_level_commas(input: &str) -> Option<Vec<&str>> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
            }
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.checked_sub(1)?,
            b',' if depth == 0 => {
                out.push(&input[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if depth != 0 {
        return None;
    }
    out.push(&input[start..]);
    Some(out)
}

/// 按顶层（括号深度 0、非引号内）单个 `/` 切分（超过 1 个 `/` 返回 `None`）。
fn split_top_level_slash(input: &str) -> Option<(&str, Option<&str>)> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut slash_pos: Option<usize> = None;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
            }
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.checked_sub(1)?,
            b'/' if depth == 0 => {
                if slash_pos.is_some() {
                    return None;
                }
                slash_pos = Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    if depth != 0 {
        return None;
    }
    match slash_pos {
        Some(pos) => Some((
            input[..pos].trim_ascii(),
            Some(input[pos + 1..].trim_ascii()),
        )),
        None => Some((input.trim_ascii(), None)),
    }
}

/// 按顶层空白切分静态 CSS 原子（保留函数调用与引号串完整，拆分独立 `/` 分隔符）。
fn split_top_level_space(input: &str) -> Option<Vec<&str>> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'"' | b'\'' => {
                if start.is_none() {
                    start = Some(i);
                }
                let q = b;
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
                i += 1;
                continue;
            }
            b'(' | b'[' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth += 1;
            }
            b')' | b']' => {
                depth = depth.checked_sub(1)?;
            }
            b',' if depth == 0 => return None,
            b'/' if depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(&input[s..i]);
                }
                out.push(&input[i..i + 1]);
            }
            b if b.is_ascii_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(&input[s..i]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(i);
                }
            }
        }
        i += 1;
    }
    if depth != 0 {
        return None;
    }
    if let Some(s) = start {
        out.push(&input[s..]);
    }
    Some(out)
}

fn parse_static_atom(tok: &str, depth: usize) -> Option<CssValue> {
    if depth > 12 || tok.is_empty() {
        return None;
    }
    if tok == "/" {
        return Some(CssValue::Delim('/'));
    }
    // 引号字符串
    if (tok.starts_with('"') && tok.ends_with('"') || tok.starts_with('\'') && tok.ends_with('\''))
        && tok.len() >= 2
    {
        let inner = &tok[1..tok.len() - 1];
        if inner.contains('\\') || inner.contains(tok.as_bytes()[0] as char) {
            return None;
        }
        return Some(CssValue::String(inner.to_owned()));
    }
    // 十六进制颜色
    if let Some(hex) = tok.strip_prefix('#') {
        let rgba = parse_hex_color(hex)?;
        return Some(CssValue::Color(CssColor::Hex(rgba)));
    }
    // 函数调用
    if let Some(open) = tok.find('(')
        && tok.ends_with(')')
    {
        let fname = &tok[..open];
        if !is_plain_css_ident(fname) {
            return None;
        }
        // 确保 `open` 的配对闭括号恰好位于字符串末尾（拒绝 `rgb(1,2,3)rgb(4,5,6)`）。
        if !paren_matches_end(tok, open) {
            return None;
        }
        let raw_inner = &tok[open + 1..tok.len() - 1];
        let inner = raw_inner.trim_ascii();
        let lower = fname.to_ascii_lowercase();
        return match lower.as_str() {
            "var" => parse_static_var(raw_inner, depth + 1),
            "rgb" | "rgba" => parse_static_rgb(inner, depth + 1),
            "hsl" | "hsla" => parse_static_hsl(inner, depth + 1),
            "oklch" => parse_static_oklch(inner, depth + 1),
            "color-mix" => parse_static_color_mix(inner, depth + 1),
            "calc" | "min" | "max" | "clamp" => parse_static_calc_fn(&lower, inner, depth + 1),
            "url" => parse_static_url_fn(inner),
            "attr" => parse_static_attr_fn(inner, depth + 1),
            other if !zenui_css_ir::value::is_css_math_fn_name(other) => {
                parse_static_generic_fn(other, inner, depth + 1)
            }
            _ => None,
        };
    }
    // CSS-wide 关键字
    if tok.eq_ignore_ascii_case("initial") {
        return Some(CssValue::Wide(CssWideKeyword::Initial));
    }
    if tok.eq_ignore_ascii_case("inherit") {
        return Some(CssValue::Wide(CssWideKeyword::Inherit));
    }
    if tok.eq_ignore_ascii_case("unset") {
        return Some(CssValue::Wide(CssWideKeyword::Unset));
    }
    if tok.eq_ignore_ascii_case("revert") {
        return Some(CssValue::Wide(CssWideKeyword::Revert));
    }
    if tok.eq_ignore_ascii_case("revert-layer") {
        return Some(CssValue::Wide(CssWideKeyword::RevertLayer));
    }
    // 数值 / 百分比 / 维度
    if let Some(v) = parse_static_number_or_dim(tok) {
        return Some(v);
    }
    // 颜色关键字（保留原始拼写以供 `extract_ident_text` 在 `font: menu` / `transition-property: background` 还原；
    // 废弃系统色在颜色属性上由 `capability_color::is_color_value` 单源拒绝）
    if tok.eq_ignore_ascii_case("currentcolor") {
        let raw = (tok != "currentcolor").then(|| Box::<str>::from(tok));
        return Some(CssValue::Color(CssColor::CurrentColor(raw)));
    }
    if let Some(idx) = lookup_named_color_index(tok)
        && let Some((name, rgba)) = named_color_by_index(idx)
    {
        let raw = (tok != name).then(|| Box::<str>::from(tok));
        return Some(CssValue::Color(CssColor::Named { name, rgba, raw }));
    }
    if let Some(sys) = SystemColor::from_css(tok) {
        let raw = (tok != sys.canonical_lower()).then(|| Box::<str>::from(tok));
        return Some(CssValue::Color(CssColor::System { color: sys, raw }));
    }
    // 常规 CSS 标识符
    if is_plain_css_ident(tok) {
        return Some(CssValue::Ident(tok.to_owned()));
    }
    None
}

fn paren_matches_end(tok: &str, open: usize) -> bool {
    let bytes = tok.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i >= bytes.len() {
                    return false;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1 == bytes.len();
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn is_plain_css_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let valid_first = bytes[0].is_ascii_alphabetic()
        || bytes[0] == b'_'
        || (bytes[0] == b'-'
            && bytes.len() >= 2
            && (bytes[1].is_ascii_alphabetic() || bytes[1] == b'_' || bytes[1] == b'-'));
    valid_first
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_supported_other_unit(lower: &str) -> bool {
    matches!(
        lower,
        "cm" | "mm"
            | "q"
            | "in"
            | "pc"
            | "rex"
            | "rch"
            | "rcap"
            | "ric"
            | "vmin"
            | "vmax"
            | "vb"
            | "vi"
            | "svi"
            | "svb"
            | "svmin"
            | "svmax"
            | "lvi"
            | "lvb"
            | "lvmin"
            | "lvmax"
            | "dvi"
            | "dvb"
            | "dvmin"
            | "dvmax"
            | "dpi"
            | "dpcm"
            | "dppx"
            | "x"
            | "hz"
            | "khz"
    )
}

fn parse_static_number_or_dim(tok: &str) -> Option<CssValue> {
    let bytes = tok.as_bytes();
    let mut i = 0usize;
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let mut has_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digit = true;
            i += 1;
        }
    }
    if !has_digit {
        return None;
    }
    // 科学计数法指数（如 `1e-2`）
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    let num: f64 = tok[..i].parse().ok()?;
    if !num.is_finite() {
        return None;
    }
    let suffix = &tok[i..];
    if suffix.is_empty() {
        return Some(CssValue::Number(num));
    }
    if suffix == "%" {
        return Some(CssValue::Percentage(num));
    }
    if !suffix.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let lower = suffix.to_ascii_lowercase();
    let unit = Unit::from_css(&lower);
    if matches!(unit, Unit::Other(_)) && !is_supported_other_unit(&lower) {
        return None;
    }
    Some(CssValue::Dimension { value: num, unit })
}

fn parse_hex_color(hex: &str) -> Option<[u8; 4]> {
    let b = hex.as_bytes();
    let hex_digit = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let pair = |hi: u8, lo: u8| -> Option<u8> { Some((hex_digit(hi)? << 4) | hex_digit(lo)?) };
    match b.len() {
        3 => Some([pair(b[0], b[0])?, pair(b[1], b[1])?, pair(b[2], b[2])?, 255]),
        4 => Some([
            pair(b[0], b[0])?,
            pair(b[1], b[1])?,
            pair(b[2], b[2])?,
            pair(b[3], b[3])?,
        ]),
        6 => Some([pair(b[0], b[1])?, pair(b[2], b[3])?, pair(b[4], b[5])?, 255]),
        8 => Some([
            pair(b[0], b[1])?,
            pair(b[2], b[3])?,
            pair(b[4], b[5])?,
            pair(b[6], b[7])?,
        ]),
        _ => None,
    }
}

fn parse_static_var(inner: &str, depth: usize) -> Option<CssValue> {
    let comma_pos = split_top_level_commas(inner)?;
    let (name_raw, fb_opt) = if comma_pos.len() == 1 {
        (inner.trim_ascii(), None)
    } else {
        let first_len = comma_pos[0].len();
        (
            inner[..first_len].trim_ascii(),
            Some(&inner[first_len + 1..]),
        )
    };
    if !PropertyId::is_valid_custom_name(name_raw)
        || name_raw.len() > MAX_INTERNED_NAME_BYTES
        || !name_raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let (fallback, fallback_raw) = match fb_opt {
        None => (None, None),
        Some(fb) => {
            let fb_trimmed = fb.trim_ascii();
            if fb_trimmed.is_empty() {
                (Some(Box::new(CssValue::Empty)), Some(fb.to_owned()))
            } else {
                let val = parse_static_value_depth(fb_trimmed, depth)?;
                (Some(Box::new(val)), Some(fb.to_owned()))
            }
        }
    };
    Some(CssValue::Var {
        name: name_raw.to_owned(),
        fallback,
        fallback_raw,
    })
}

fn is_none_ident(v: &CssValue) -> bool {
    matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("none"))
}

fn parse_static_rgb(inner: &str, depth: usize) -> Option<CssValue> {
    let parts = split_top_level_commas(inner)?;
    if parts.len() == 3 || parts.len() == 4 {
        let r = parse_static_atom(parts[0].trim_ascii(), depth)?;
        let g = parse_static_atom(parts[1].trim_ascii(), depth)?;
        let b = parse_static_atom(parts[2].trim_ascii(), depth)?;
        let alpha = if parts.len() == 4 {
            let a = parse_static_atom(parts[3].trim_ascii(), depth)?;
            if is_none_ident(&a) {
                return None;
            }
            Some(Box::new(a))
        } else {
            None
        };
        // CSS Color 4 传统逗号语法：禁止 `none`，且 R/G/B 禁止混用数字与百分比。
        if is_none_ident(&r) || is_none_ident(&g) || is_none_ident(&b) {
            return None;
        }
        let any_num = [&r, &g, &b]
            .iter()
            .any(|c| matches!(c, CssValue::Number(_)));
        let any_pct = [&r, &g, &b]
            .iter()
            .any(|c| matches!(c, CssValue::Percentage(_)));
        if any_num && any_pct {
            return None;
        }
        return Some(CssValue::Color(CssColor::Rgb {
            r: Box::new(r),
            g: Box::new(g),
            b: Box::new(b),
            alpha,
        }));
    }
    if parts.len() != 1 {
        return None;
    }
    let (rgb_part, alpha_part) = split_top_level_slash(inner)?;
    let chans = split_top_level_space(rgb_part)?;
    if chans.len() != 3 {
        return None;
    }
    let r = parse_static_atom(chans[0], depth)?;
    let g = parse_static_atom(chans[1], depth)?;
    let b = parse_static_atom(chans[2], depth)?;
    let alpha = match alpha_part {
        Some(a) => Some(Box::new(parse_static_atom(a, depth)?)),
        None => None,
    };
    Some(CssValue::Color(CssColor::Rgb {
        r: Box::new(r),
        g: Box::new(g),
        b: Box::new(b),
        alpha,
    }))
}

fn parse_static_hsl(inner: &str, depth: usize) -> Option<CssValue> {
    let parts = split_top_level_commas(inner)?;
    if parts.len() == 3 || parts.len() == 4 {
        let h = parse_static_atom(parts[0].trim_ascii(), depth)?;
        let s = parse_static_atom(parts[1].trim_ascii(), depth)?;
        let l = parse_static_atom(parts[2].trim_ascii(), depth)?;
        let alpha = if parts.len() == 4 {
            let a = parse_static_atom(parts[3].trim_ascii(), depth)?;
            if is_none_ident(&a) {
                return None;
            }
            Some(Box::new(a))
        } else {
            None
        };
        if is_none_ident(&h) || is_none_ident(&s) || is_none_ident(&l) {
            return None;
        }
        return Some(CssValue::Color(CssColor::Hsl {
            h: Box::new(h),
            s: Box::new(s),
            l: Box::new(l),
            alpha,
            legacy_comma: true,
        }));
    }
    if parts.len() != 1 {
        return None;
    }
    let (hsl_part, alpha_part) = split_top_level_slash(inner)?;
    let chans = split_top_level_space(hsl_part)?;
    if chans.len() != 3 {
        return None;
    }
    let h = parse_static_atom(chans[0], depth)?;
    let s = parse_static_atom(chans[1], depth)?;
    let l = parse_static_atom(chans[2], depth)?;
    let alpha = match alpha_part {
        Some(a) => Some(Box::new(parse_static_atom(a, depth)?)),
        None => None,
    };
    Some(CssValue::Color(CssColor::Hsl {
        h: Box::new(h),
        s: Box::new(s),
        l: Box::new(l),
        alpha,
        legacy_comma: false,
    }))
}

fn parse_static_oklch(inner: &str, depth: usize) -> Option<CssValue> {
    if split_top_level_commas(inner)?.len() != 1 {
        return None;
    }
    let (chans_part, alpha_part) = split_top_level_slash(inner)?;
    let chans = split_top_level_space(chans_part)?;
    if chans.len() != 3 {
        return None;
    }
    let l = parse_static_atom(chans[0], depth)?;
    let c = parse_static_atom(chans[1], depth)?;
    let h = parse_static_atom(chans[2], depth)?;
    let alpha = match alpha_part {
        Some(a) => Some(Box::new(parse_static_atom(a, depth)?)),
        None => None,
    };
    Some(CssValue::Color(CssColor::Oklch {
        l: Box::new(l),
        c: Box::new(c),
        h: Box::new(h),
        alpha,
    }))
}

fn parse_static_color_mix(inner: &str, depth: usize) -> Option<CssValue> {
    let parts = split_top_level_commas(inner)?;
    if parts.len() != 3 {
        return None;
    }
    let head = split_top_level_space(parts[0].trim_ascii())?;
    if head.len() < 2 || !head[0].eq_ignore_ascii_case("in") {
        return None;
    }
    let space = ColorSpace::from_css(head[1])?;
    let hue_method = match head.len() {
        2 => None,
        4 if head[3].eq_ignore_ascii_case("hue") && space.is_polar() => {
            Some(HueInterpolationMethod::from_css(head[2])?)
        }
        _ => return None,
    };
    let parse_stop = |seg: &str| -> Option<ColorMixStop> {
        let items = split_top_level_space(seg.trim_ascii())?;
        match items.as_slice() {
            [a] => Some(ColorMixStop {
                color: parse_static_atom(a, depth)?,
                percentage: None,
            }),
            [a, b] => {
                let va = parse_static_atom(a, depth)?;
                let vb = parse_static_atom(b, depth)?;
                if matches!(vb, CssValue::Percentage(_) | CssValue::Calc(_)) {
                    Some(ColorMixStop {
                        color: va,
                        percentage: Some(vb),
                    })
                } else if matches!(va, CssValue::Percentage(_) | CssValue::Calc(_)) {
                    Some(ColorMixStop {
                        color: vb,
                        percentage: Some(va),
                    })
                } else {
                    None
                }
            }
            _ => None,
        }
    };
    let left = parse_stop(parts[1])?;
    let right = parse_stop(parts[2])?;
    Some(CssValue::Color(CssColor::ColorMix {
        space,
        hue_method,
        left: Box::new(left),
        right: Box::new(right),
    }))
}

fn parse_static_url_fn(inner: &str) -> Option<CssValue> {
    if inner.is_empty() {
        return Some(CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String(String::new())],
        });
    }
    if (inner.starts_with('"') && inner.ends_with('"')
        || inner.starts_with('\'') && inner.ends_with('\''))
        && inner.len() >= 2
    {
        let s = &inner[1..inner.len() - 1];
        if s.contains('\\') || s.contains(inner.as_bytes()[0] as char) {
            return None;
        }
        return Some(CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String(s.to_owned())],
        });
    }
    if inner
        .bytes()
        .any(|b| b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'(' | b')'))
    {
        return None;
    }
    Some(CssValue::Function {
        name: "url".to_owned(),
        args: vec![CssValue::String(inner.to_owned())],
    })
}

fn parse_static_attr_fn(inner: &str, depth: usize) -> Option<CssValue> {
    if depth > 12 || inner.is_empty() {
        return None;
    }
    let parts = split_top_level_commas(inner)?;
    if parts.is_empty() || parts.len() > 2 {
        return None;
    }
    let hdr_parts = split_top_level_space(parts[0].trim_ascii())?;
    if hdr_parts.is_empty() || hdr_parts.len() > 2 || !is_plain_css_ident(hdr_parts[0]) {
        return None;
    }
    let name_val = CssValue::Ident(hdr_parts[0].to_owned());
    let header_val = if hdr_parts.len() == 1 {
        name_val
    } else {
        let ty_tok = hdr_parts[1];
        let ty_val = if ty_tok == "%" {
            CssValue::Delim('%')
        } else if let Some(open) = ty_tok.find('(')
            && ty_tok.ends_with(')')
            && ty_tok[..open].eq_ignore_ascii_case("type")
            && paren_matches_end(ty_tok, open)
        {
            let syn_raw = ty_tok[open + 1..ty_tok.len() - 1].trim_ascii();
            if syn_raw.is_empty() {
                return None;
            }
            let syn_val = parse_static_attr_type_tokens(syn_raw)?;
            CssValue::Function {
                name: "type".to_owned(),
                args: vec![syn_val],
            }
        } else if is_plain_css_ident(ty_tok) {
            CssValue::Ident(ty_tok.to_owned())
        } else {
            return None;
        };
        CssValue::List {
            separator: ListSeparator::Space,
            items: vec![name_val, ty_val],
        }
    };
    let mut args = Vec::with_capacity(parts.len());
    args.push(header_val);
    if let Some(fb) = parts.get(1) {
        let fb_trimmed = fb.trim_ascii();
        if fb_trimmed.is_empty() {
            args.push(CssValue::Empty);
        } else {
            args.push(parse_static_value_depth(fb_trimmed, depth + 1)?);
        }
    }
    Some(CssValue::Function {
        name: "attr".to_owned(),
        args,
    })
}

fn parse_static_attr_type_tokens(syn: &str) -> Option<CssValue> {
    let bytes = syn.as_bytes();
    let mut items = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if matches!(b, b'<' | b'>' | b'|' | b'*' | b'+' | b'#') {
            items.push(CssValue::Delim(b as char));
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
        {
            i += 1;
        }
        if i == start {
            return None;
        }
        items.push(CssValue::Ident(syn[start..i].to_owned()));
    }
    match items.len() {
        0 => None,
        1 => items.pop(),
        _ => Some(CssValue::List {
            separator: ListSeparator::Space,
            items,
        }),
    }
}

fn parse_static_generic_fn(lower: &str, inner: &str, depth: usize) -> Option<CssValue> {
    if inner.is_empty() {
        return Some(CssValue::Function {
            name: lower.to_owned(),
            args: Vec::new(),
        });
    }
    let parts = split_top_level_commas(inner)?;
    let mut args = Vec::with_capacity(parts.len());
    for seg in parts {
        let seg = seg.trim_ascii();
        if seg.is_empty() {
            return None;
        }
        args.push(parse_static_space_list(seg, depth)?);
    }
    Some(CssValue::Function {
        name: lower.to_owned(),
        args,
    })
}

fn parse_static_calc_fn(lower: &str, inner: &str, depth: usize) -> Option<CssValue> {
    let expr = parse_static_calc_fn_expr(lower, inner, depth)?;
    infer_calc_dim_type(&expr)?;
    Some(CssValue::Calc(expr))
}

fn parse_static_calc_fn_expr(lower: &str, inner: &str, depth: usize) -> Option<CalcExpr> {
    if depth > 12 || inner.is_empty() {
        return None;
    }
    match lower {
        "calc" => {
            if split_top_level_commas(inner)?.len() != 1 {
                return None;
            }
            parse_static_calc_sum(inner, depth)
        }
        "min" | "max" => {
            let parts = split_top_level_commas(inner)?;
            if parts.is_empty() {
                return None;
            }
            let mut items = Vec::with_capacity(parts.len());
            for seg in parts {
                items.push(parse_static_calc_sum(seg.trim_ascii(), depth)?);
            }
            if lower == "min" {
                Some(CalcExpr::Min(items))
            } else {
                Some(CalcExpr::Max(items))
            }
        }
        "clamp" => {
            let parts = split_top_level_commas(inner)?;
            if parts.len() != 3 {
                return None;
            }
            Some(CalcExpr::Clamp(
                Box::new(parse_static_calc_sum(parts[0].trim_ascii(), depth)?),
                Box::new(parse_static_calc_sum(parts[1].trim_ascii(), depth)?),
                Box::new(parse_static_calc_sum(parts[2].trim_ascii(), depth)?),
            ))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum StaticCalcTok<'a> {
    Add,
    Sub,
    Mul,
    Div,
    Atom(&'a str),
}

fn tokenize_static_calc<'a>(input: &'a str) -> Option<Vec<StaticCalcTok<'a>>> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match bytes[i] {
            b'*' => {
                out.push(StaticCalcTok::Mul);
                i += 1;
            }
            b'/' => {
                out.push(StaticCalcTok::Div);
                i += 1;
            }
            b'+' | b'-'
                if i > 0
                    && bytes[i - 1].is_ascii_whitespace()
                    && i + 1 < bytes.len()
                    && bytes[i + 1].is_ascii_whitespace() =>
            {
                out.push(if bytes[i] == b'+' {
                    StaticCalcTok::Add
                } else {
                    StaticCalcTok::Sub
                });
                i += 1;
            }
            b'(' => {
                let start = i;
                let mut depth = 1usize;
                i += 1;
                while i < bytes.len() && depth > 0 {
                    match bytes[i] {
                        b'"' | b'\'' => {
                            let q = bytes[i];
                            i += 1;
                            while i < bytes.len() && bytes[i] != q {
                                i += 1;
                            }
                            if i >= bytes.len() {
                                return None;
                            }
                        }
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
                if depth != 0 {
                    return None;
                }
                out.push(StaticCalcTok::Atom(&input[start..i]));
            }
            _ => {
                let start = i;
                let mut depth = 0usize;
                while i < bytes.len() {
                    let b = bytes[i];
                    if depth == 0 && (b.is_ascii_whitespace() || matches!(b, b'*' | b'/' | b')')) {
                        break;
                    }
                    if b == b'"' || b == b'\'' {
                        let q = b;
                        i += 1;
                        while i < bytes.len() && bytes[i] != q {
                            i += 1;
                        }
                        if i >= bytes.len() {
                            return None;
                        }
                    } else if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth = depth.checked_sub(1)?;
                    }
                    i += 1;
                }
                if depth != 0 || i == start {
                    return None;
                }
                out.push(StaticCalcTok::Atom(&input[start..i]));
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn parse_static_calc_sum(input: &str, depth: usize) -> Option<CalcExpr> {
    if depth > 12 {
        return None;
    }
    let toks = tokenize_static_calc(input)?;
    let mut pos = 0usize;
    let expr = parse_calc_sum_toks(&toks, &mut pos, depth)?;
    (pos == toks.len()).then_some(expr)
}

fn parse_calc_sum_toks(
    toks: &[StaticCalcTok<'_>],
    pos: &mut usize,
    depth: usize,
) -> Option<CalcExpr> {
    let mut lhs = parse_calc_prod_toks(toks, pos, depth)?;
    while let Some(tok) = toks.get(*pos).copied() {
        match tok {
            StaticCalcTok::Add => {
                *pos += 1;
                let rhs = parse_calc_prod_toks(toks, pos, depth)?;
                lhs = CalcExpr::Add(Box::new(lhs), Box::new(rhs));
            }
            StaticCalcTok::Sub => {
                *pos += 1;
                let rhs = parse_calc_prod_toks(toks, pos, depth)?;
                lhs = CalcExpr::Sub(Box::new(lhs), Box::new(rhs));
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn parse_calc_prod_toks(
    toks: &[StaticCalcTok<'_>],
    pos: &mut usize,
    depth: usize,
) -> Option<CalcExpr> {
    let mut lhs = parse_calc_atom_tok(toks, pos, depth)?;
    while let Some(tok) = toks.get(*pos).copied() {
        match tok {
            StaticCalcTok::Mul => {
                *pos += 1;
                let rhs = parse_calc_atom_tok(toks, pos, depth)?;
                lhs = CalcExpr::Mul(Box::new(lhs), Box::new(rhs));
            }
            StaticCalcTok::Div => {
                *pos += 1;
                let rhs = parse_calc_atom_tok(toks, pos, depth)?;
                lhs = CalcExpr::Div(Box::new(lhs), Box::new(rhs));
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn parse_calc_atom_tok(
    toks: &[StaticCalcTok<'_>],
    pos: &mut usize,
    depth: usize,
) -> Option<CalcExpr> {
    let StaticCalcTok::Atom(raw) = *toks.get(*pos)? else {
        return None;
    };
    *pos += 1;
    if raw.starts_with('(') && raw.ends_with(')') && raw.len() >= 2 {
        return parse_static_calc_sum(raw[1..raw.len() - 1].trim_ascii(), depth + 1);
    }
    if let Some(open) = raw.find('(')
        && raw.ends_with(')')
        && paren_matches_end(raw, open)
    {
        let fname = raw[..open].to_ascii_lowercase();
        let raw_inner = &raw[open + 1..raw.len() - 1];
        let inner = raw_inner.trim_ascii();
        if fname == "var" {
            let parsed_var = parse_static_var(raw_inner, depth + 1)?;
            let CssValue::Var {
                ref name,
                ref fallback,
                ref fallback_raw,
            } = parsed_var
            else {
                return None;
            };
            return Some(CalcExpr::Var {
                name: name.clone(),
                fallback: fallback.clone(),
                fallback_raw: fallback_raw.clone(),
            });
        }
        return parse_static_calc_fn_expr(&fname, inner, depth + 1);
    }
    if raw.eq_ignore_ascii_case("pi") {
        return Some(CalcExpr::Const(CalcConst::Pi));
    }
    if raw.eq_ignore_ascii_case("e") {
        return Some(CalcExpr::Const(CalcConst::E));
    }
    if raw.eq_ignore_ascii_case("infinity") {
        return Some(CalcExpr::Const(CalcConst::Infinity));
    }
    if raw.eq_ignore_ascii_case("-infinity") {
        return Some(CalcExpr::Const(CalcConst::NegInfinity));
    }
    if raw.eq_ignore_ascii_case("nan") {
        return Some(CalcExpr::Const(CalcConst::NaN));
    }
    match parse_static_number_or_dim(raw)? {
        CssValue::Number(v) => Some(CalcExpr::Number(v)),
        CssValue::Percentage(v) => Some(CalcExpr::Percentage(v)),
        CssValue::Dimension { value, ref unit } => Some(CalcExpr::Dimension {
            value,
            unit: unit.clone(),
        }),
        _ => None,
    }
}

/// 轻量报价感知逗号切分器，供 `FontFamilyId` 字体族解析脱离 `zenui-css-value-parse`。
pub(crate) fn parse_static_font_family_items(raw: &str) -> Vec<(String, bool)> {
    let bytes = raw.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i <= bytes.len() {
        let at_end = i == bytes.len();
        if !at_end && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let q = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if at_end || bytes[i] == b',' {
            let seg = raw[start..i].trim_ascii();
            if !seg.is_empty() {
                if (seg.starts_with('"') && seg.ends_with('"')
                    || seg.starts_with('\'') && seg.ends_with('\''))
                    && seg.len() >= 2
                {
                    let inner = &seg[1..seg.len() - 1];
                    if !inner.is_empty() {
                        out.push((inner.to_owned(), true));
                    }
                } else {
                    let normalized = seg.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
                    if !normalized.is_empty() {
                        out.push((normalized, false));
                    }
                }
            }
            start = i + 1;
        }
        i += 1;
    }
    out
}

/// 迭代提取 `CssValue` AST 中引用的全部 `var(--name)` 自定义属性名（零词法器依赖）。
#[cfg(not(feature = "runtime-css"))]
pub(crate) fn collect_var_names_from_css_value(
    root: &CssValue,
    out: &mut std::collections::BTreeSet<String>,
) {
    use zenui_css_ir::value::CalcMathArg;
    enum Node<'a> {
        Val(&'a CssValue),
        Calc(&'a CalcExpr),
    }
    let mut stack = vec![Node::Val(root)];
    while let Some(node) = stack.pop() {
        match node {
            Node::Val(v) => match v {
                CssValue::Var { name, fallback, .. } => {
                    if PropertyId::is_valid_custom_name(name) {
                        out.insert(name.clone());
                    }
                    if let Some(fb) = fallback.as_deref() {
                        stack.push(Node::Val(fb));
                    }
                }
                CssValue::Calc(expr) => stack.push(Node::Calc(expr)),
                CssValue::List { items, .. } => {
                    for it in items {
                        stack.push(Node::Val(it));
                    }
                }
                CssValue::Function { args, .. } => {
                    for a in args {
                        stack.push(Node::Val(a));
                    }
                }
                CssValue::Color(c) => match c {
                    CssColor::Rgb { r, g, b, alpha } => {
                        stack.push(Node::Val(r));
                        stack.push(Node::Val(g));
                        stack.push(Node::Val(b));
                        if let Some(a) = alpha.as_deref() {
                            stack.push(Node::Val(a));
                        }
                    }
                    CssColor::Hsl { h, s, l, alpha, .. } => {
                        stack.push(Node::Val(h));
                        stack.push(Node::Val(s));
                        stack.push(Node::Val(l));
                        if let Some(a) = alpha.as_deref() {
                            stack.push(Node::Val(a));
                        }
                    }
                    CssColor::Oklch { l, c, h, alpha } => {
                        stack.push(Node::Val(l));
                        stack.push(Node::Val(c));
                        stack.push(Node::Val(h));
                        if let Some(a) = alpha.as_deref() {
                            stack.push(Node::Val(a));
                        }
                    }
                    CssColor::ColorMix { left, right, .. } => {
                        stack.push(Node::Val(&left.color));
                        if let Some(p) = &left.percentage {
                            stack.push(Node::Val(p));
                        }
                        stack.push(Node::Val(&right.color));
                        if let Some(p) = &right.percentage {
                            stack.push(Node::Val(p));
                        }
                    }
                    _ => {}
                },
                CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                    stack.push(Node::Val(inner));
                }
                _ => {}
            },
            Node::Calc(expr) => match expr {
                CalcExpr::Var { name, fallback, .. } => {
                    if PropertyId::is_valid_custom_name(name) {
                        out.insert(name.clone());
                    }
                    if let Some(fb) = fallback.as_deref() {
                        stack.push(Node::Val(fb));
                    }
                }
                CalcExpr::Neg(a) => stack.push(Node::Calc(a)),
                CalcExpr::Add(a, b)
                | CalcExpr::Sub(a, b)
                | CalcExpr::Mul(a, b)
                | CalcExpr::Div(a, b) => {
                    stack.push(Node::Calc(a));
                    stack.push(Node::Calc(b));
                }
                CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                    for x in xs {
                        stack.push(Node::Calc(x));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    stack.push(Node::Calc(a));
                    stack.push(Node::Calc(b));
                    stack.push(Node::Calc(c));
                }
                CalcExpr::MathFn { args, .. } => {
                    for arg in args {
                        if let CalcMathArg::Expr(e) = arg {
                            stack.push(Node::Calc(e));
                        }
                    }
                }
                _ => {}
            },
        }
    }
}
