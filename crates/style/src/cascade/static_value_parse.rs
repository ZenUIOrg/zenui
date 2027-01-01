//! 无解析器轻量静态 CSS 值解析器（供纯静态模式下的 `InlineDecl::parse_single_property`、
//! `Theme::set_custom_var`、临时自定义属性与关键帧颜色插值共用）。
//!
//! 仅接受良构、无 `;`/`{`/`}`/未闭合分组/转义注入的简单 CSS 值（标量、单位、颜色、`rgb()`/`rgba()`、
//! 简单 `var()`、关键字及空格分隔原子列表）；复杂 CSS 语法严格 fail-closed 返回 `None`。

use zenui_css_ir::value::{
    CssColor, CssValue, CssWideKeyword, ListSeparator, SystemColor, Unit, lookup_named_color_index,
    named_color_by_index,
};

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
                    if bytes[i] == b'\\' {
                        // 简单静态路径拒绝字符串内复杂转义，保持 fail-closed。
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

/// 将简单 CSS 值文本解析为 [`CssValue`]（支持单值、颜色、`rgb`/`rgba`、`var()` 与空格分隔列表）。
pub(crate) fn parse_static_css_value(raw: &str) -> Option<CssValue> {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty() {
        return Some(CssValue::Empty);
    }
    if !is_safe_static_value_syntax(trimmed) {
        return None;
    }
    let parts = split_top_level_space(trimmed)?;
    if parts.is_empty() {
        return Some(CssValue::Empty);
    }
    if parts.len() == 1 {
        return parse_static_atom(parts[0], 0);
    }
    let mut items = Vec::with_capacity(parts.len());
    for part in parts {
        items.push(parse_static_atom(part, 0)?);
    }
    Some(CssValue::List {
        separator: ListSeparator::Space,
        items,
    })
}

/// 按顶层空白切分简单 CSS 原子（保留 `rgb(...)` / `var(...)` / 引号串完整）。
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
            b',' if depth == 0 => {
                // 逗号列表交由复杂解析器处理（`rgb()` 内部逗号在 `depth > 0` 内保留）。
                return None;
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
    if depth > 8 || tok.is_empty() {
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
    // 函数调用：`var(...)`、`rgb(...)`、`rgba(...)`
    if let Some(open) = tok.find('(')
        && tok.ends_with(')')
    {
        let fname = &tok[..open];
        let inner = tok[open + 1..tok.len() - 1].trim_ascii();
        if fname.eq_ignore_ascii_case("var") {
            return parse_static_var(inner, depth + 1);
        }
        if fname.eq_ignore_ascii_case("rgb") || fname.eq_ignore_ascii_case("rgba") {
            return parse_static_rgb(inner, depth + 1);
        }
        return None;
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
    // 颜色关键字（`currentColor`、标准命名色、非废弃系统色）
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
        let raw = Some(Box::<str>::from(tok));
        if sys.is_deprecated_css_name(raw.as_deref()) {
            return None;
        }
        return Some(CssValue::Color(CssColor::System { color: sys, raw }));
    }
    // 常规 CSS 标识符（ASCII 字母/数字/`-`/`_`，不能以数字开头）
    if is_plain_css_ident(tok) {
        return Some(CssValue::Ident(tok.to_owned()));
    }
    None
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
    if matches!(unit, Unit::Other(_)) {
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
    let (name_raw, fb_opt) = match inner.find(',') {
        Some(idx) => (
            inner[..idx].trim_ascii(),
            Some(inner[idx + 1..].trim_ascii()),
        ),
        None => (inner.trim_ascii(), None),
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
        Some("") => (Some(Box::new(CssValue::Empty)), Some(String::new())),
        Some(fb) => {
            let parts = split_top_level_space(fb)?;
            let val = if parts.len() == 1 {
                parse_static_atom(parts[0], depth)?
            } else {
                let mut items = Vec::with_capacity(parts.len());
                for p in parts {
                    items.push(parse_static_atom(p, depth)?);
                }
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                }
            };
            (Some(Box::new(val)), Some(fb.to_owned()))
        }
    };
    Some(CssValue::Var {
        name: name_raw.to_owned(),
        fallback,
        fallback_raw,
    })
}

fn parse_static_rgb(inner: &str, depth: usize) -> Option<CssValue> {
    if inner.contains(',') {
        let parts: Vec<&str> = inner.split(',').map(str::trim_ascii).collect();
        if parts.len() != 3 && parts.len() != 4 {
            return None;
        }
        let r = parse_static_atom(parts[0], depth)?;
        let g = parse_static_atom(parts[1], depth)?;
        let b = parse_static_atom(parts[2], depth)?;
        let alpha = if parts.len() == 4 {
            Some(Box::new(parse_static_atom(parts[3], depth)?))
        } else {
            None
        };
        return Some(CssValue::Color(CssColor::Rgb {
            r: Box::new(r),
            g: Box::new(g),
            b: Box::new(b),
            alpha,
        }));
    }
    let (rgb_part, alpha_part) = match inner.split_once('/') {
        Some((l, r)) => (l.trim_ascii(), Some(r.trim_ascii())),
        None => (inner, None),
    };
    let chans: Vec<&str> = rgb_part.split_ascii_whitespace().collect();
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
                    i += 2;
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

/// 纯静态模式下的单属性 `property: value` 声明构造（零 `zenui-css-value-parse`）。
///
/// 严格 fail-closed：拒绝非法属性名、顶层 `;`、`{`/`}`、`!important`、未闭合分组、注释与复杂表达式。
#[cfg(not(feature = "runtime-css"))]
pub(crate) fn parse_static_single_property(
    property: &str,
    value: &str,
    matrix: super::capability::CapabilityMatrix,
) -> Result<Vec<super::value::Decl>, super::sheet::SheetParseError> {
    use super::capability::{
        CapabilityError, CapabilityProfile, CapabilityStatus, RuleTargetContext, cap_hint,
        cap_reason,
    };
    use super::capability_resolve::check_standard_decl_parts_for_current;
    use super::decl_validate::is_valid_full_cascade_decl;
    use super::property::{InternCapacityError, StandardProperty};
    use super::sheet::SheetParseError;
    use super::value::{
        CascadeSystemColor, CascadeWideKeyword, CompactColor, CompactUnit, Decl, DeclInternError,
        F32Bits, NamedColorId, StagedBlobPoolEntry, Value,
    };
    use super::value_helpers::needs_raw_lexeme_preservation;

    let trimmed_prop = property.trim();
    if trimmed_prop.is_empty() || trimmed_prop != property {
        return Err(SheetParseError::Parse(format!(
            "invalid CSS property name `{property}`"
        )));
    }
    let prop_bytes = trimmed_prop.as_bytes();
    let valid_ident_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80;
    let valid_prop_ident = prop_bytes.iter().all(|&b| valid_ident_byte(b))
        && !prop_bytes[0].is_ascii_digit()
        && !(prop_bytes[0] == b'-' && (prop_bytes.len() == 1 || prop_bytes[1].is_ascii_digit()))
        && trimmed_prop != "--";
    if !valid_prop_ident {
        return Err(SheetParseError::Parse(format!(
            "invalid CSS property name `{property}`"
        )));
    }

    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if !is_safe_static_value_syntax(trimmed) {
        return Err(SheetParseError::Parse(
            "single-property CSS value contains disallowed syntax or unbalanced delimiters"
                .to_owned(),
        ));
    }

    let is_full = matrix.profile() == CapabilityProfile::FullCascade;
    if PropertyId::is_valid_custom_name(trimmed_prop) {
        if trimmed_prop.len() > MAX_INTERNED_NAME_BYTES {
            return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
                InternCapacityError,
            )));
        }
        let ast = parse_static_css_value(trimmed).ok_or(SheetParseError::UnsupportedInput(
            "complex dynamic custom property value requires the `runtime-css` feature",
        ))?;
        if let CssValue::Wide(kw) = ast {
            let (ids, _, _) = Decl::commit_decoded_blob_tables(&[trimmed_prop], Vec::new(), &[])?;
            return Ok(vec![Decl::new(
                PropertyId::Custom(ids[0]),
                Value::Wide(CascadeWideKeyword::from_css(kw)),
                false,
            )]);
        }
        let staged = StagedBlobPoolEntry::prepare_custom(ast, trimmed, trimmed)?;
        let (ids, pool_ids, _) =
            Decl::commit_decoded_blob_tables(&[trimmed_prop], vec![staged], &[])?;
        return Ok(vec![Decl::new(
            PropertyId::Custom(ids[0]),
            Value::CustomRaw(pool_ids[0]),
            false,
        )]);
    }

    let lower = if trimmed_prop.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(trimmed_prop.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(trimmed_prop)
    };
    let Some(std_prop) = StandardProperty::from_css_name(lower.as_ref()) else {
        if is_full {
            return Ok(Vec::new());
        }
        return Err(SheetParseError::Capability(CapabilityError::new(
            trimmed_prop,
            CapabilityStatus::Unsupported {
                reason: cap_reason!("unknown CSS property"),
                suggestion: cap_hint!("check the property spelling or use a `--custom` property"),
            },
        )));
    };

    let ast = parse_static_css_value(trimmed).ok_or(SheetParseError::UnsupportedInput(
        "complex dynamic CSS single-property value requires the `runtime-css` feature",
    ))?;
    if is_full {
        if !is_valid_full_cascade_decl(std_prop, &ast, Some(trimmed)) {
            return Ok(Vec::new());
        }
    } else {
        // 单源 ADR-0086 Tier-A（CURRENT）属性与值校验，与 runtime-css 严格等价。
        check_standard_decl_parts_for_current(
            std_prop,
            &ast,
            Some(trimmed),
            RuleTargetContext::INLINE,
        )?;
    }

    let preserve_raw = needs_raw_lexeme_preservation(std_prop, trimmed);
    let inline_val = if preserve_raw {
        None
    } else {
        match &ast {
            CssValue::Empty => Some(Value::Empty),
            CssValue::Wide(kw) => Some(Value::Wide(CascadeWideKeyword::from_css(*kw))),
            CssValue::Number(v) if v.is_finite() => F32Bits::from_f64_exact(*v).map(Value::Number),
            CssValue::Percentage(v) if v.is_finite() => {
                F32Bits::from_f64_exact(*v).map(Value::Percentage)
            }
            CssValue::Dimension { value: v, unit } if v.is_finite() => CompactUnit::from_css(unit)
                .zip(F32Bits::from_f64_exact(*v))
                .map(|(u, b)| Value::Dimension(b, u)),
            CssValue::Color(CssColor::Hex(rgba)) => Some(Value::Color(CompactColor::Srgba(*rgba))),
            CssValue::Color(CssColor::Named {
                name, raw: None, ..
            }) => NamedColorId::from_name(name).map(|id| Value::Color(CompactColor::Named(id))),
            CssValue::Color(CssColor::CurrentColor(None)) => {
                Some(Value::Color(CompactColor::CurrentColor))
            }
            CssValue::Color(CssColor::System { color, raw: None }) => Some(Value::Color(
                CompactColor::System(CascadeSystemColor::from_css(*color)),
            )),
            _ => None,
        }
    };
    let val = if let Some(v) = inline_val {
        v
    } else {
        let tag_is_var = matches!(ast, CssValue::Var { .. });
        let tag_is_ident = matches!(ast, CssValue::Ident(_));
        let raw_opt = (preserve_raw
            || super::value::css_value_contains_var(&ast)
            || super::value::css_value_contains_attr(&ast))
        .then_some(trimmed);
        let staged = StagedBlobPoolEntry::prepare_css(ast, raw_opt)?;
        let (_, pool_ids, _) = Decl::commit_decoded_blob_tables(&[], vec![staged], &[])?;
        if tag_is_var {
            Value::Var(pool_ids[0])
        } else if tag_is_ident {
            Value::Ident(pool_ids[0])
        } else {
            Value::Complex(pool_ids[0])
        }
    };
    Ok(vec![Decl::new(PropertyId::Standard(std_prop), val, false)])
}

/// 迭代提取 `CssValue` AST 中引用的全部 `var(--name)` 自定义属性名（零词法器依赖）。
#[cfg(not(feature = "runtime-css"))]
pub(crate) fn collect_var_names_from_css_value(
    root: &CssValue,
    out: &mut std::collections::BTreeSet<String>,
) {
    use zenui_css_ir::value::{CalcExpr, CalcMathArg};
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
