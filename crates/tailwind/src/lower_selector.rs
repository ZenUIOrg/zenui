//! Tailwind 下沉阶段的选择器拼接、`&` 代换与死分支裁剪辅助。

use zenui_css::lexer::trim_css_ascii_ws;
use zenui_css::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, SelectorProfile, SimpleSelector,
    parse_selector_list,
};
use zenui_style::cascade::SheetParseError;

/// 单个下沉选择器文本允许的最大字节上限，防止重复多 `&` 任意变体叠加造成指数内存爆炸。
pub(crate) const MAX_LOWERED_SELECTOR_BYTES: usize = 16_384;

/// 按 CSS Nesting Level 1 语义逐逗号分支组合外层选择器 `outer` 与嵌套选择器 `nested`：
/// - 含未引用 `&` 的分支把 `&` 替换为 `outer`（多分支/组合符外层按需包 `:is(...)`）；
/// - 不含 `&` 的分支按隐式后代（或前导组合符）前置 `outer`（多分支外层包 `:is(outer)`），
///   避免如 `[.a,&]:p-4`、`[&_p,.a]:m-2`、`before:[.a,.b:not(&)]:p-4` 泄漏未限定作用域的裸全局 `.a`。
pub(crate) fn combine_nested_selector(
    outer: &str,
    nested: &str,
) -> Result<String, SheetParseError> {
    let outer_has_comma = has_top_level_comma(outer);
    let raw_branches = crate::candidate::split_top_level(nested, ',');
    if raw_branches.iter().all(|b| b.trim_ascii().is_empty()) {
        return Ok(String::new());
    }
    let mut combined_branches = Vec::with_capacity(raw_branches.len());
    let mut total_bytes = 0usize;

    for raw_branch in raw_branches {
        let branch = trim_css_ascii_ws(raw_branch);
        let part = if branch.is_empty() {
            // Tailwind 4.3.5 在展平非嵌套任意变体（如 `[&.a,]`、`[,&.a]`、`[&.a,,&.b]`）时，
            // 空逗号分支等价于裸外层选择器（含逗号的外层按 `:is(outer)` 分组）。
            if outer_has_comma {
                let needed = outer.len() + 5;
                if needed > MAX_LOWERED_SELECTOR_BYTES {
                    return Err(SheetParseError::Parse(format!(
                        "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                    )));
                }
                format!(":is({outer})")
            } else {
                if outer.len() > MAX_LOWERED_SELECTOR_BYTES {
                    return Err(SheetParseError::Parse(format!(
                        "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                    )));
                }
                outer.to_owned()
            }
        } else if crate::candidate::has_unquoted_amp(branch) {
            substitute_amp_checked(branch, outer)?
        } else if outer_has_comma {
            let needed = outer.len() + branch.len() + 6;
            if needed > MAX_LOWERED_SELECTOR_BYTES {
                return Err(SheetParseError::Parse(format!(
                    "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                )));
            }
            format!(":is({outer}) {branch}")
        } else {
            let needed = outer.len() + branch.len() + 1;
            if needed > MAX_LOWERED_SELECTOR_BYTES {
                return Err(SheetParseError::Parse(format!(
                    "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                )));
            }
            format!("{outer} {branch}")
        };
        if !combined_branches.is_empty() {
            total_bytes = total_bytes.saturating_add(2);
        }
        total_bytes = total_bytes.saturating_add(part.len());
        if total_bytes > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        combined_branches.push(part);
    }

    Ok(combined_branches.join(", "))
}

fn is_dead_complex_selector(sel: &ComplexSelector) -> bool {
    compound_is_dead(&sel.head) || sel.tail.iter().any(|(_, c)| compound_is_dead(c))
}

fn compound_is_dead(comp: &CompoundSelector) -> bool {
    comp.simples.iter().any(|s| match s {
        SimpleSelector::PseudoClass(
            PseudoClass::Is(list)
            | PseudoClass::Where(list)
            | PseudoClass::NthChildOf(_, list)
            | PseudoClass::NthLastChildOf(_, list),
        ) => list.is_empty() || list.iter().all(is_dead_complex_selector),
        SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
            rels.is_empty() || rels.iter().all(|r| is_dead_complex_selector(&r.selector))
        }
        _ => false,
    })
}

/// 判定选择器串在顶层逗号分隔列表中是否包含空白分支（如 `&.a,`、`,&.a`、`&.a,,&.b`）。
///
/// CSS Nesting Level 1 中原生嵌套选择器若含空逗号分支属于语法错误，整条嵌套规则必须被浏览器丢弃。
pub(crate) fn has_empty_top_level_comma_branch(selector: &str) -> bool {
    let branches = crate::candidate::split_top_level(selector, ',');
    branches.len() > 1 && branches.iter().any(|b| b.trim_ascii().is_empty())
}

/// 逐顶层逗号分支校验并剪除因伪元素嵌套展开为空 `:is()` 而恒不匹配的死分支。
/// 若含空逗号分支、全部分支非法或恒不匹配则返回 `None`；否则返回拼接后的合法活选择器串。
pub(crate) fn prune_dead_selector_branches(selector: &str) -> Option<String> {
    let raw_branches = crate::candidate::split_top_level(selector, ',');
    let mut live_branches = Vec::with_capacity(raw_branches.len());
    for raw_branch in raw_branches {
        let branch = trim_css_ascii_ws(raw_branch);
        if branch.is_empty() {
            return None;
        }
        let Ok(parsed) = parse_selector_list(branch, SelectorProfile::FullCascade) else {
            return None;
        };
        if parsed
            .selectors
            .iter()
            .any(|sel| !is_dead_complex_selector(sel))
        {
            live_branches.push(branch);
        }
    }
    if live_branches.is_empty() {
        return None;
    }
    let joined = live_branches.join(", ");
    parse_selector_list(&joined, SelectorProfile::FullCascade)
        .ok()
        .map(|_| joined)
}

/// 判定选择器串在顶层（括号、方括号与引号外）是否包含逗号分隔的多个选择器。
pub(crate) fn has_top_level_comma(selector: &str) -> bool {
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in selector.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// 判定选择器串在引号与转义之外是否包含伪元素双冒号 `::`。
pub(crate) fn has_unquoted_double_colon(selector: &str) -> bool {
    let bytes = selector.as_bytes();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            return true;
        }
        i += 1;
    }
    false
}

/// 判定选择器串在顶层（括号、方括号与引号外）是否包含组合符（空白、`>`、`+`、`~`）。
pub(crate) fn has_top_level_combinator(selector: &str) -> bool {
    let trimmed = trim_css_ascii_ws(selector);
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in trimmed.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 && (c.is_ascii_whitespace() || matches!(c, '>' | '+' | '~')) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// 将模板选择器中引号外的 `&` 替换为 `replacement`（保留引号内字面 `&`）；
/// 按 CSS Nesting Level 1 与 Tailwind 4.3.5 `replaceSelector` 语义替换 `&`：
/// 当 `replacement` 含顶层逗号、含顶层组合符且 `&` 不在顶层分支起始位置、`&` 后紧接非分隔/非复合起首字符
///（防止与标识符/转义/`*` 词法黏连伪造选择器或 hook），或 `&` 位于复合选择器内且 `replacement` 以类型/`*`
/// 开头时，惰性包裹为 `:is(...)`；输出字节数超过 [`MAX_LOWERED_SELECTOR_BYTES`] 时立即返回错误。
pub(crate) fn substitute_amp_checked(
    template: &str,
    replacement: &str,
) -> Result<String, SheetParseError> {
    if !template.contains('&') {
        if template.len() > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        return Ok(template.to_owned());
    }
    if template.trim_ascii() == "&" {
        if replacement.len() > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        return Ok(replacement.to_owned());
    }
    let has_comma = has_top_level_comma(replacement);
    let has_comb = !has_comma && has_top_level_combinator(replacement);
    let rep_starts_non_compound_sigil = replacement
        .trim_ascii_start()
        .chars()
        .next()
        .is_some_and(|c| !matches!(c, '.' | '#' | ':' | '[' | '&'));
    let mut wrapped: Option<String> = None;
    let mut out = String::with_capacity(
        (template.len() + replacement.len() + 6).min(MAX_LOWERED_SELECTOR_BYTES),
    );
    let mut depth = 0usize;
    let mut at_branch_start = true;
    let mut prev_was_compound_boundary = true;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            out.push(ch);
            escaped = false;
            at_branch_start = false;
            prev_was_compound_boundary = false;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            at_branch_start = false;
            prev_was_compound_boundary = false;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch == q {
                in_quote = None;
            }
            at_branch_start = false;
            prev_was_compound_boundary = false;
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            out.push(ch);
            at_branch_start = false;
            prev_was_compound_boundary = false;
            continue;
        }
        if ch == '&' {
            let followed_by_gluing_or_type = chars.peek().copied().is_some_and(|nc| {
                !matches!(
                    nc,
                    ' ' | '\t'
                        | '\n'
                        | '\r'
                        | '\x0c'
                        | ','
                        | '>'
                        | '+'
                        | '~'
                        | ')'
                        | '.'
                        | '#'
                        | ':'
                        | '['
                        | '&'
                )
            });
            let need_wrap = has_comma
                || (has_comb && !(depth == 0 && at_branch_start))
                || followed_by_gluing_or_type
                || (!prev_was_compound_boundary && rep_starts_non_compound_sigil);
            let chunk: &str = if need_wrap {
                wrapped
                    .get_or_insert_with(|| format!(":is({replacement})"))
                    .as_str()
            } else {
                replacement
            };
            if out.len().saturating_add(chunk.len()) > MAX_LOWERED_SELECTOR_BYTES {
                return Err(SheetParseError::Parse(format!(
                    "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                )));
            }
            out.push_str(chunk);
            at_branch_start = false;
            prev_was_compound_boundary = false;
            continue;
        }
        if out.len().saturating_add(ch.len_utf8()) > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        match ch {
            '(' => {
                depth += 1;
                at_branch_start = false;
                prev_was_compound_boundary = true;
            }
            '[' => {
                depth += 1;
                at_branch_start = false;
                prev_was_compound_boundary = false;
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                at_branch_start = false;
                prev_was_compound_boundary = false;
            }
            ',' => {
                if depth == 0 {
                    at_branch_start = true;
                }
                prev_was_compound_boundary = true;
            }
            '>' | '+' | '~' => {
                at_branch_start = false;
                prev_was_compound_boundary = true;
            }
            c if c.is_ascii_whitespace() => {
                if depth != 0 {
                    at_branch_start = false;
                }
                prev_was_compound_boundary = true;
            }
            _ => {
                at_branch_start = false;
                prev_was_compound_boundary = false;
            }
        }
        out.push(ch);
    }
    Ok(out)
}

/// 将用于复合变体内层的选择器按连续 `&+` 段落剥去前导 `&+` 或替换为单个 `*`，
/// 与 Tailwind 4.3.5 `replaceAmps` 语义一致（确保 `&&` → `*`、`&&.foo` → `.foo`、`.a&&.b` → `.a**.b`）。
pub(crate) fn strip_amp_for_compound(selector: &str) -> String {
    let bytes = selector.as_bytes();
    let mut out = String::with_capacity(selector.len());
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = selector[i..].chars().next().expect("valid char boundary");
        let ch_len = ch.len_utf8();
        if escaped {
            out.push(ch);
            escaped = false;
            i += ch_len;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            i += ch_len;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch as u32 == u32::from(q) {
                in_quote = None;
            }
            i += ch_len;
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch as u8);
            out.push(ch);
            i += ch_len;
            continue;
        }
        if ch != '&' {
            out.push(ch);
            i += ch_len;
            continue;
        }
        let run_start = i;
        while i < bytes.len() && bytes[i] == b'&' {
            i += 1;
        }
        let run_end = i;
        let at_compound_start = run_start == 0
            || matches!(
                bytes[run_start - 1],
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b'('
            );
        let followed_by_compound = bytes.get(run_end).is_some_and(|&b| {
            !matches!(
                b,
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b')'
            )
        });
        if at_compound_start && followed_by_compound {
            // `&&.foo` / `&[a]` -> 剥去前导 `&+`。
        } else if at_compound_start {
            // 独立 `&&` / `&` -> 单个通配符 `*`。
            out.push('*');
        } else {
            // 复合选择器中段的 `&` 逐个替换为 `*`（如 `.a&&.b` -> `.a**.b`）。
            for _ in run_start..run_end {
                out.push('*');
            }
        }
    }
    out
}

fn complex_has_pseudo_element(sel: &ComplexSelector) -> bool {
    sel.head.pseudo_element.is_some() || sel.tail.iter().any(|(_, c)| c.pseudo_element.is_some())
}

/// 按 CSS Nesting Level 1 与 Selectors 4 宽容 `:is()` 列表语义：
/// 当嵌套规则把外层选择器代换给 `&` 时，丢弃包含伪元素的逗号分支；
/// 若所有分支均含伪元素（或为空），返回无匹配空列表 `:is()`。
pub(crate) fn desugar_nested_parent_for_amp(parent_selector: &str) -> String {
    let mut live = Vec::new();
    for raw in crate::candidate::split_top_level(parent_selector, ',') {
        let branch = trim_css_ascii_ws(raw);
        if branch.is_empty() {
            continue;
        }
        let Ok(parsed) = parse_selector_list(branch, SelectorProfile::FullCascade) else {
            continue;
        };
        if !parsed.selectors.iter().any(complex_has_pseudo_element) {
            live.push(branch);
        }
    }
    if live.is_empty() {
        ":is()".to_owned()
    } else {
        live.join(", ")
    }
}
