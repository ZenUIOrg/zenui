//! Tailwind 下沉阶段的选择器拼接、`&` 代换与死分支裁剪辅助。

use zenui_css::lexer::trim_css_ascii_ws;
use zenui_css::parser::is_hard_resource_limit_error;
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
    let multi_branch = raw_branches.len() > 1;
    let mut combined_branches = Vec::with_capacity(raw_branches.len());
    let mut total_bytes = 0usize;

    for raw_branch in raw_branches {
        let branch = trim_css_ascii_ws(raw_branch);
        let prepend_outer = |b: &str| -> Result<String, SheetParseError> {
            if outer_has_comma {
                let needed = outer.len() + b.len() + 6;
                if needed > MAX_LOWERED_SELECTOR_BYTES {
                    return Err(SheetParseError::Parse(format!(
                        "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                    )));
                }
                Ok(format!(":is({outer}) {b}"))
            } else {
                let needed = outer.len() + b.len() + 1;
                if needed > MAX_LOWERED_SELECTOR_BYTES {
                    return Err(SheetParseError::Parse(format!(
                        "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                    )));
                }
                Ok(format!("{outer} {b}"))
            }
        };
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
        } else if branch == "&" {
            // Tailwind 4.3.5 对整条规则为裸 `&` 保持原样展开，但多逗号分支中的裸 `&` 节点
            //（如 `[#a,&]:[&,.c]`、`[.a>&]:[&,.b]`）在 `replaceSelector` 中保留 `:is(outer)` 包裹。
            if multi_branch {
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
        } else if branch.contains('&') {
            let (replaced, did_replace) = substitute_amp_checked_with_flag(branch, outer)?;
            if did_replace {
                replaced
            } else {
                // `&` 仅出现在引号、属性选择器 `[...]` 或非选择器伪类（如 `:lang(&)`）内时未发生代换，
                // 与 Tailwind 4.3.5 一致回退为后代前置外层选择器。
                prepend_outer(branch)?
            }
        } else {
            prepend_outer(branch)?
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

/// 校验下沉选择器语法合法性，硬资源上限错误（如嵌套深度或组合符链超限）向上传播而非吞作死选择器。
pub(crate) fn is_valid_lowered_selector(selector: &str) -> Result<bool, SheetParseError> {
    match parse_selector_list(selector, SelectorProfile::FullCascade) {
        Ok(_) => Ok(true),
        Err(err) if is_hard_resource_limit_error(&err) => {
            Err(SheetParseError::Parse(err.to_string()))
        }
        Err(_) => Ok(false),
    }
}

/// 逐顶层逗号分支校验并剪除因伪元素嵌套展开为空 `:is()` 而恒不匹配的死分支。
/// 若含空逗号分支、全部分支非法或恒不匹配则返回 `Ok(None)`；硬资源上限错误返回 `Err`。
pub(crate) fn prune_dead_selector_branches(
    selector: &str,
) -> Result<Option<String>, SheetParseError> {
    let raw_branches = crate::candidate::split_top_level(selector, ',');
    let mut live_branches = Vec::with_capacity(raw_branches.len());
    for raw_branch in raw_branches {
        let branch = trim_css_ascii_ws(raw_branch);
        if branch.is_empty() {
            return Ok(None);
        }
        let parsed = match parse_selector_list(branch, SelectorProfile::FullCascade) {
            Ok(parsed) => parsed,
            Err(err) if is_hard_resource_limit_error(&err) => {
                return Err(SheetParseError::Parse(err.to_string()));
            }
            Err(_) => return Ok(None),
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
        return Ok(None);
    }
    let joined = live_branches.join(", ");
    match parse_selector_list(&joined, SelectorProfile::FullCascade) {
        Ok(_) => Ok(Some(joined)),
        Err(err) if is_hard_resource_limit_error(&err) => {
            Err(SheetParseError::Parse(err.to_string()))
        }
        Err(_) => Ok(None),
    }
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

/// 判断裁剪后的 `replacement` 是否为单个裸类型选择器或通配符（不含复合分界符、组合符或逗号），
/// 对应 Tailwind 4.3.5 `replaceSelector` 中的 `isUniversal(repAst[0]) || isTypeSelector(repAst[0])`：
/// 像 `"div"`、` "*"`、`"*|div"` 返回 `true`，而 `"div.cls"` 属于 compound 返回 `false`。
fn is_single_type_or_universal(s: &str) -> bool {
    let t = s.trim_ascii();
    let Some(first) = t.chars().next() else {
        return false;
    };
    if matches!(
        first,
        '.' | '#' | ':' | '[' | '&' | ',' | '>' | '+' | '~' | '(' | ')' | '"' | '\''
    ) {
        return false;
    }
    let mut escaped = false;
    for (idx, ch) in t.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if matches!(
            ch,
            '.' | '#' | ':' | '[' | ']' | '(' | ')' | '&' | ',' | '>' | '+' | '~' | '"' | '\''
        ) || ch.is_ascii_whitespace()
        {
            return false;
        }
        // `*` 仅允许作为首字符（`*` 或命名空间 `*|div`）；后续出现 `*`（如 `div*`）属于复合选择器。
        if ch == '*' && idx > 0 {
            return false;
        }
    }
    true
}

/// 扫描同一复合选择器中 `&` 之后的剩余片段，判断是否包含任何通配符 `*` 或类型选择器兄弟，
/// 对应 Tailwind 4.3.5 `replaceSelector` 中的 `siblings.slice(index + 1).some(isUniversal || isTypeSelector)`。
fn compound_tail_has_type_or_universal(rest: &str) -> bool {
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut at_simple_start = true;
    for ch in rest.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        if paren_depth > 0 || bracket_depth > 0 {
            match ch {
                '\\' => escaped = true,
                '"' | '\'' => in_quote = Some(ch),
                '(' if bracket_depth == 0 => paren_depth += 1,
                ')' if bracket_depth == 0 => {
                    paren_depth -= 1;
                    if paren_depth == 0 {
                        at_simple_start = true;
                    }
                }
                '[' => bracket_depth += 1,
                ']' if bracket_depth > 0 => {
                    bracket_depth -= 1;
                    if bracket_depth == 0 && paren_depth == 0 {
                        at_simple_start = true;
                    }
                }
                _ => {}
            }
            continue;
        }
        // 顶层空白、逗号、组合符或外层函数 `)` 结束当前复合选择器。
        if ch.is_ascii_whitespace() || matches!(ch, ',' | '>' | '+' | '~' | ')') {
            return false;
        }
        if at_simple_start {
            match ch {
                '.' | '#' | ':' => at_simple_start = false,
                '[' => {
                    bracket_depth = 1;
                    at_simple_start = false;
                }
                '&' => {}
                // 其余任意起首字符（含 `*`、类型标识符、`-`、`\`、`|` 等）均为通配符或类型/黏连续段。
                _ => return true,
            }
        } else {
            match ch {
                '\\' => escaped = true,
                '*' => return true,
                '(' => paren_depth = 1,
                '[' => bracket_depth = 1,
                '&' => at_simple_start = true,
                '.' | '#' | ':' => at_simple_start = false,
                _ => {}
            }
        }
    }
    false
}

#[derive(Clone, Copy)]
struct ParenFrame {
    is_selector_fn: bool,
    awaiting_nth_of: bool,
    at_branch_start: bool,
    seen_comma: bool,
    stripped_leading_star: bool,
}

/// 按 Tailwind 4.3.5 选择器解析器识别括号内承载选择器 AST 的伪类函数（大小写敏感，排除 `::` 伪元素）。
fn classify_paren_fn(out: &str) -> (bool, bool) {
    let bytes = out.as_bytes();
    let mut start = bytes.len();
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'-') {
        start -= 1;
    }
    if start == 0 || bytes[start - 1] != b':' || (start >= 2 && bytes[start - 2] == b':') {
        return (false, false);
    }
    match &out[start..] {
        "not" | "where" | "has" | "is" | "-moz-any" | "-webkit-any" => (true, false),
        "nth-child" | "nth-last-child" => (false, true),
        _ => (false, false),
    }
}

/// 将模板选择器中引号外的 `&` 替换为 `replacement`（保留引号内、`[...]` 属性与非选择器函数内的字面 `&`）；
/// 按 Tailwind 4.3.5 `replaceSelector` 语义追踪每层选择器函数括号栈并按需惰性包裹 `:is(...)`：
/// 1. `replacement` 含顶层逗号；
/// 2. 裸 `&` 直接位于逗号列表分支中（如 `:has(&, .b)`、`:has(.b, &)`、`:nth-child(2n of &, .b)`）；
/// 3. `replacement` 含顶层组合符且 `&` 不在当前选择器/函数分支起始位置（`&` 之前已出现组合符或前置简单选择器）；
/// 4. 同一复合选择器中 `&` 之后的任意兄弟含通配符 `*` 或类型选择器/黏连续段；
/// 5. `&` 位于复合选择器非首位置且 `replacement` 为单个裸类型或通配符（非复合选择器）；
///
/// 满足上述任一条件时惰性包裹为 `:is(...)`，并同步执行复合选择器开头冗余 `*` 剥离（命名空间 `*|...` 除外）；
/// 输出字节数超过 [`MAX_LOWERED_SELECTOR_BYTES`] 时立即返回错误。
pub(crate) fn substitute_amp_checked(
    template: &str,
    replacement: &str,
) -> Result<String, SheetParseError> {
    substitute_amp_checked_with_flag(template, replacement).map(|(out, _)| out)
}

fn substitute_amp_checked_with_flag(
    template: &str,
    replacement: &str,
) -> Result<(String, bool), SheetParseError> {
    if !template.contains('&') {
        if template.len() > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        return Ok((template.to_owned(), false));
    }
    if template.trim_ascii() == "&" {
        if replacement.len() > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        return Ok((replacement.to_owned(), true));
    }
    let has_comma = has_top_level_comma(replacement);
    let has_comb = !has_comma && has_top_level_combinator(replacement);
    let rep_is_single_type_or_universal =
        !has_comma && !has_comb && is_single_type_or_universal(replacement);
    let mut wrapped: Option<String> = None;
    let mut out = String::with_capacity(
        (template.len() + replacement.len() + 6).min(MAX_LOWERED_SELECTOR_BYTES),
    );
    let mut frames = vec![ParenFrame {
        is_selector_fn: true,
        awaiting_nth_of: false,
        at_branch_start: true,
        seen_comma: false,
        stripped_leading_star: false,
    }];
    let mut bracket_depth = 0usize;
    let mut prev_was_compound_boundary = true;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut did_replace = false;
    let mut chars = template.chars();
    while let Some(ch) = chars.next() {
        if escaped {
            out.push(ch);
            escaped = false;
            if let Some(f) = frames.last_mut() {
                f.at_branch_start = false;
                f.stripped_leading_star = false;
            }
            prev_was_compound_boundary = false;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            if let Some(f) = frames.last_mut() {
                f.at_branch_start = false;
                f.stripped_leading_star = false;
            }
            prev_was_compound_boundary = false;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch == q {
                in_quote = None;
            }
            if let Some(f) = frames.last_mut() {
                f.at_branch_start = false;
                f.stripped_leading_star = false;
            }
            prev_was_compound_boundary = false;
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            out.push(ch);
            if let Some(f) = frames.last_mut() {
                f.at_branch_start = false;
                f.stripped_leading_star = false;
            }
            prev_was_compound_boundary = false;
            continue;
        }
        let active_sel = bracket_depth == 0 && frames.last().is_some_and(|f| f.is_selector_fn);
        if ch == '*' && active_sel && prev_was_compound_boundary {
            let next_in_same_compound = chars.as_str().chars().next().is_some_and(|nc| {
                !nc.is_ascii_whitespace() && !matches!(nc, '|' | ',' | '>' | '+' | '~' | ')' | ']')
            });
            if next_in_same_compound {
                if let Some(f) = frames.last_mut() {
                    f.stripped_leading_star = true;
                }
                continue;
            }
        }
        if ch == '&' && active_sel {
            did_replace = true;
            let rest = chars.as_str();
            let frame = *frames.last().expect("base frame present");
            let next_non_ws = rest.chars().find(|c| !c.is_ascii_whitespace());
            let bare_in_comma_list = frame.at_branch_start
                && prev_was_compound_boundary
                && !frame.stripped_leading_star
                && (next_non_ws == Some(',')
                    || (frame.seen_comma
                        && if frames.len() > 1 {
                            next_non_ws == Some(')')
                        } else {
                            next_non_ws.is_none()
                        }));
            let need_wrap = has_comma
                || bare_in_comma_list
                || (has_comb && !frame.at_branch_start)
                || compound_tail_has_type_or_universal(rest)
                || (!prev_was_compound_boundary && rep_is_single_type_or_universal);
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
            if let Some(f) = frames.last_mut() {
                f.at_branch_start = false;
                f.stripped_leading_star = false;
            }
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
                if bracket_depth == 0 {
                    let parent_active = frames.last().is_some_and(|f| f.is_selector_fn);
                    let (is_sel, await_of) = if parent_active {
                        classify_paren_fn(&out)
                    } else {
                        (false, false)
                    };
                    if let Some(f) = frames.last_mut() {
                        f.at_branch_start = false;
                        f.stripped_leading_star = false;
                    }
                    frames.push(ParenFrame {
                        is_selector_fn: is_sel,
                        awaiting_nth_of: await_of,
                        at_branch_start: true,
                        seen_comma: false,
                        stripped_leading_star: false,
                    });
                    prev_was_compound_boundary = true;
                } else {
                    prev_was_compound_boundary = false;
                }
            }
            '[' => {
                bracket_depth += 1;
                if let Some(f) = frames.last_mut() {
                    f.at_branch_start = false;
                    f.stripped_leading_star = false;
                }
                prev_was_compound_boundary = false;
            }
            ')' => {
                if bracket_depth == 0 && frames.len() > 1 {
                    frames.pop();
                }
                if let Some(f) = frames.last_mut() {
                    f.at_branch_start = false;
                    f.stripped_leading_star = false;
                }
                prev_was_compound_boundary = false;
            }
            ']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                if let Some(f) = frames.last_mut() {
                    f.at_branch_start = false;
                    f.stripped_leading_star = false;
                }
                prev_was_compound_boundary = false;
            }
            ',' => {
                if bracket_depth == 0 {
                    if let Some(f) = frames.last_mut() {
                        f.at_branch_start = true;
                        f.seen_comma = true;
                        f.stripped_leading_star = false;
                    }
                    prev_was_compound_boundary = true;
                }
            }
            '>' | '+' | '~' => {
                if bracket_depth == 0 {
                    if let Some(f) = frames.last_mut() {
                        f.at_branch_start = false;
                        f.stripped_leading_star = false;
                    }
                    prev_was_compound_boundary = true;
                }
            }
            c if c.is_ascii_whitespace() => {
                if bracket_depth == 0 {
                    if frames.last().is_some_and(|f| f.awaiting_nth_of)
                        && out.ends_with("of")
                        && out
                            .as_bytes()
                            .get(out.len().wrapping_sub(3))
                            .is_some_and(u8::is_ascii_whitespace)
                    {
                        if let Some(f) = frames.last_mut() {
                            f.awaiting_nth_of = false;
                            f.is_selector_fn = true;
                            f.at_branch_start = true;
                            f.seen_comma = false;
                            f.stripped_leading_star = false;
                        }
                    } else if let Some(f) = frames.last_mut() {
                        f.stripped_leading_star = false;
                    }
                    prev_was_compound_boundary = true;
                }
            }
            _ => {
                if let Some(f) = frames.last_mut() {
                    f.at_branch_start = false;
                    f.stripped_leading_star = false;
                }
                prev_was_compound_boundary = false;
            }
        }
        out.push(ch);
    }
    Ok((out, did_replace))
}

/// 与 Tailwind 4.3.5 `group` / `peer` 复合变体一致，按字面把所有 `&` 替换为 `replacement`
/// （含引号与属性选择器内部），同时在分配前严格校验 [`MAX_LOWERED_SELECTOR_BYTES`] 上限。
pub(crate) fn replace_all_amp_checked(
    template: &str,
    replacement: &str,
) -> Result<String, SheetParseError> {
    let amp_count = template.bytes().filter(|&b| b == b'&').count();
    if amp_count == 0 {
        if template.len() > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        return Ok(template.to_owned());
    }
    let out_len =
        (template.len() - amp_count).saturating_add(amp_count.saturating_mul(replacement.len()));
    if out_len > MAX_LOWERED_SELECTOR_BYTES {
        return Err(SheetParseError::Parse(format!(
            "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
        )));
    }
    let mut out = String::with_capacity(out_len);
    for ch in template.chars() {
        if ch == '&' {
            out.push_str(replacement);
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

/// 与 Tailwind 4.3.5 `has` / `in` / `not` 复合变体一致：
/// 先按字面把全部 `&`（含引号与属性选择器内）替换为 `*`，再仅在选择器上下文的复合选择器开头剥离冗余 `*+`
/// （保留命名空间前缀 `*|div`、独立 `&&` → `*`、复合中段 `.a&&.b` → `.a**.b` 以及 `:dir(*ltr)`/`:nth-child(*2n)` 等非选择器函数括号内字面 `*`）。
pub(crate) fn strip_amp_for_compound(selector: &str) -> String {
    let replaced = selector.replace('&', "*");
    strip_redundant_leading_stars(&replaced).into_owned()
}

/// 剥离任意变体选择器中各复合选择器段开头的冗余前导 `*`（如 `&:is(*view)` → `&:is(view)`、
/// `&>*view` → `&>view`、`&:is(**)` → `&:is(*)`），同时保留命名空间前缀 `*|...`、
/// 独立通配符 `*` 以及非选择器函数括号与属性方括号内的字面 `*`，与下沉管线 [`substitute_amp_checked`] 保持一致。
pub(crate) fn normalize_arbitrary_variant_for_check(selector: &str) -> std::borrow::Cow<'_, str> {
    if selector.starts_with('@') {
        return std::borrow::Cow::Borrowed(selector);
    }
    strip_redundant_leading_stars(selector)
}

fn strip_redundant_leading_stars(selector: &str) -> std::borrow::Cow<'_, str> {
    if !selector.contains('*') {
        return std::borrow::Cow::Borrowed(selector);
    }
    let mut out = String::with_capacity(selector.len());
    let mut frames = vec![ParenFrame {
        is_selector_fn: true,
        awaiting_nth_of: false,
        at_branch_start: true,
        seen_comma: false,
        stripped_leading_star: false,
    }];
    let mut bracket_depth = 0usize;
    let mut prev_was_compound_boundary = true;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut chars = selector.chars();
    while let Some(ch) = chars.next() {
        if escaped {
            out.push(ch);
            escaped = false;
            prev_was_compound_boundary = false;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            prev_was_compound_boundary = false;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch == q {
                in_quote = None;
            }
            prev_was_compound_boundary = false;
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            out.push(ch);
            prev_was_compound_boundary = false;
            continue;
        }
        let active_sel = bracket_depth == 0 && frames.last().is_some_and(|f| f.is_selector_fn);
        if ch == '*' && active_sel && prev_was_compound_boundary {
            let next_in_same_compound = chars.as_str().chars().next().is_some_and(|nc| {
                !nc.is_ascii_whitespace() && !matches!(nc, '|' | ',' | '>' | '+' | '~' | ')' | ']')
            });
            if next_in_same_compound {
                continue;
            }
        }
        match ch {
            '(' => {
                if bracket_depth == 0 {
                    let parent_active = frames.last().is_some_and(|f| f.is_selector_fn);
                    let (is_sel, await_of) = if parent_active {
                        classify_paren_fn(&out)
                    } else {
                        (false, false)
                    };
                    frames.push(ParenFrame {
                        is_selector_fn: is_sel,
                        awaiting_nth_of: await_of,
                        at_branch_start: true,
                        seen_comma: false,
                        stripped_leading_star: false,
                    });
                    prev_was_compound_boundary = true;
                } else {
                    prev_was_compound_boundary = false;
                }
            }
            '[' => {
                bracket_depth += 1;
                prev_was_compound_boundary = false;
            }
            ')' => {
                if bracket_depth == 0 && frames.len() > 1 {
                    frames.pop();
                }
                prev_was_compound_boundary = false;
            }
            ']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                prev_was_compound_boundary = false;
            }
            ',' | '>' | '+' | '~' if bracket_depth == 0 => {
                prev_was_compound_boundary = true;
            }
            c if c.is_ascii_whitespace() && bracket_depth == 0 => {
                if frames.last().is_some_and(|f| f.awaiting_nth_of)
                    && out.ends_with("of")
                    && out
                        .as_bytes()
                        .get(out.len().wrapping_sub(3))
                        .is_some_and(u8::is_ascii_whitespace)
                    && let Some(f) = frames.last_mut()
                {
                    f.awaiting_nth_of = false;
                    f.is_selector_fn = true;
                }
                prev_was_compound_boundary = true;
            }
            _ => {
                prev_was_compound_boundary = false;
            }
        }
        out.push(ch);
    }
    std::borrow::Cow::Owned(out)
}

fn complex_has_pseudo_element(sel: &ComplexSelector) -> bool {
    sel.head.pseudo_element.is_some() || sel.tail.iter().any(|(_, c)| c.pseudo_element.is_some())
}

/// 按 CSS Nesting Level 1 与 Selectors 4 宽容 `:is()` 列表语义：
/// 当嵌套规则把外层选择器代换给 `&` 时，丢弃包含伪元素的逗号分支；
/// 若所有分支均含伪元素（或为空），返回无匹配空列表 `:is()`；硬资源上限错误向上传播。
pub(crate) fn desugar_nested_parent_for_amp(
    parent_selector: &str,
) -> Result<String, SheetParseError> {
    let mut live = Vec::new();
    for raw in crate::candidate::split_top_level(parent_selector, ',') {
        let branch = trim_css_ascii_ws(raw);
        if branch.is_empty() {
            continue;
        }
        let parsed = match parse_selector_list(branch, SelectorProfile::FullCascade) {
            Ok(parsed) => parsed,
            Err(err) if is_hard_resource_limit_error(&err) => {
                return Err(SheetParseError::Parse(err.to_string()));
            }
            Err(_) => continue,
        };
        if !parsed.selectors.iter().any(complex_has_pseudo_element) {
            live.push(branch);
        }
    }
    if live.is_empty() {
        Ok(":is()".to_owned())
    } else {
        Ok(live.join(", "))
    }
}

/// 将 `not-*` 复合变体按 Tailwind 4.3.5 De Morgan 规则下沉到选择器或 at-rule 包装器。
pub(crate) fn apply_not_compound(
    wrapper: crate::lower::RuleWrapper,
    inner_wrappers: &[crate::lower::RuleWrapper],
) -> Result<Vec<crate::lower::RuleWrapper>, SheetParseError> {
    use crate::lower::RuleWrapper;
    use crate::utility_capability_slots::toggle_not_at_rule_prelude;

    if inner_wrappers.len() != 1 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for iw in inner_wrappers {
        // 不可取反的 at-rule（如 `@starting-style`）与伪元素选择器不得生成 `not-*` 规则。
        if iw
            .at_rules
            .iter()
            .any(|(name, _)| !matches!(name.as_str(), "@media" | "@supports" | "@container"))
            || has_unquoted_double_colon(&iw.selector)
        {
            continue;
        }
        // Tailwind 4.3.5 De Morgan 双分支下沉：凡内层含 `@media (hover: hover)` 的变体
        // （含 `not-hover:`、`not-group-hover:`、`not-peer-hover:`、`not-in-hover:`、`not-has-hover:`），
        // 统一包裹在 `& { ... }` 内产出：
        // 1. `&:not(<inner_cond>)`（剥离 `@media (hover: hover)`）
        // 2. `@media not (hover: hover) { & }`
        if let Some(hover_pos) = iw
            .at_rules
            .iter()
            .position(|(n, p)| n == "@media" && p == "(hover: hover)")
        {
            let mut other_at = wrapper.at_rules.clone();
            for (idx, at) in iw.at_rules.iter().enumerate() {
                if idx != hover_pos {
                    other_at.push(at.clone());
                }
            }
            let inner_cond = strip_amp_for_compound(&iw.selector);
            out.push(RuleWrapper {
                selector: substitute_amp_checked(
                    &format!("&:not({inner_cond})"),
                    &wrapper.selector,
                )?,
                at_rules: other_at.clone(),
                is_style_rule: true,
                wraps_in_amp_rule: true,
            });
            let mut neg_at = other_at;
            neg_at.push(("@media".to_owned(), "not (hover: hover)".to_owned()));
            out.push(RuleWrapper {
                selector: wrapper.selector.clone(),
                at_rules: neg_at,
                is_style_rule: true,
                wraps_in_amp_rule: true,
            });
            continue;
        }
        // 纯静态 at-rule 变体（如 `not-dark:`、`not-print:`、`not-motion-reduce:`）。
        if !iw.is_style_rule && iw.at_rules.len() == 1 {
            let (ref name, ref params) = iw.at_rules[0];
            let kw = match name.as_str() {
                "@media" => Some("media"),
                "@supports" => Some("supports"),
                "@container" => Some("container"),
                _ => None,
            };
            if let Some(kw) = kw {
                let mut neg_at = wrapper.at_rules.clone();
                neg_at.push((name.clone(), toggle_not_at_rule_prelude(kw, params, 1)));
                out.push(RuleWrapper {
                    selector: wrapper.selector.clone(),
                    at_rules: neg_at,
                    is_style_rule: wrapper.is_style_rule,
                    wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
                });
                continue;
            }
        }
        // 常规选择器取反（如 `not-disabled:`、`not-[.foo]:`、`not-open:`、`not-[&]:`）。
        let inner_cond = strip_amp_for_compound(&iw.selector);
        let combined = substitute_amp_checked(&format!("&:not({inner_cond})"), &wrapper.selector)?;
        let mut at_rules = wrapper.at_rules.clone();
        at_rules.extend(iw.at_rules.clone());
        out.push(RuleWrapper {
            selector: combined,
            at_rules,
            is_style_rule: true,
            wraps_in_amp_rule: wrapper.wraps_in_amp_rule,
        });
    }
    Ok(out)
}

fn is_plain_css_ident(raw: &str) -> bool {
    let b = raw.as_bytes();
    !b.is_empty()
        && raw != "-"
        && !b[0].is_ascii_digit()
        && !(b[0] == b'-' && b.get(1).is_some_and(u8::is_ascii_digit))
        && b.iter()
            .all(|&c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// W3C CSSOM `CSS.escape`（序列化标识符），与 Tailwind 4.3.5 `utils/escape.ts` 完全同构。
pub fn css_escape_ident(raw: &str) -> String {
    if is_plain_css_ident(raw) {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len() + 8);
    let first_is_dash = raw.starts_with('-');
    let single_dash = raw == "-";
    for (idx, ch) in raw.chars().enumerate() {
        match ch {
            '\0' => out.push('\u{FFFD}'),
            '\x01'..='\x1F' | '\x7F' => {
                use std::fmt::Write;
                let _ = write!(out, "\\{:x} ", ch as u32);
            }
            c if (idx == 0 && c.is_ascii_digit())
                || (idx == 1 && first_is_dash && c.is_ascii_digit()) =>
            {
                use std::fmt::Write;
                let _ = write!(out, "\\{:x} ", c as u32);
            }
            '-' if single_dash => out.push_str("\\-"),
            c if !c.is_ascii() || c == '-' || c == '_' || c.is_ascii_alphanumeric() => {
                out.push(c);
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}
