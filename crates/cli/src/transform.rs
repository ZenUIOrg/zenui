//! 单源组件模板展开器：托管模式（`crates/shadcn`）与拷贝模式（`zenui add`）共用同一转换核心。

use std::collections::BTreeSet;

use crate::style_map::{StyleMap, is_valid_cn_hook};

/// 将注册表模板展开为 `crates/shadcn/src/<module>.rs` 托管源码（保留 `root = ::zenui_runtime;`
/// 与 crate 内 `#[cfg(...test...)] mod tests` 块，且不重排周边格式）。
///
/// # Errors
///
/// 模板引用的任意 `cn-*` 钩子在 `style_map` 中缺失时返回错误。
pub fn expand_for_shadcn_crate(template: &str, style_map: &StyleMap) -> Result<String, String> {
    let normalized = template.replace("\r\n", "\n");
    let (prod, test_tail) = split_prod_and_test_tail(&normalized);
    let expanded_prod = expand_recipes_in_source(prod, style_map)?;
    Ok(format!("{expanded_prod}{test_tail}"))
}

/// 将注册表模板展开为用户拥有的拷贝模式源码（`src/components/ui/<module>.rs`）：
/// 1. 剥离 crate 内部 `#[cfg(...test...)] mod tests` 测试尾段；
/// 2. 仅展开用户选定风格表的 `cn-*` 钩子为标准 Tailwind `recipe!("...")`；
/// 3. 将内部 crate 路径（`zenui_ui` / `zenui_view` / `zenui_runtime` / `zenui_style` /
///    `zenui_macro` / `root = ::zenui_runtime;` / `crate::<dep>`）改写为公开 `zenui` facade 路径。
///
/// # Errors
///
/// 模板引用的任意 `cn-*` 钩子在 `style_map` 中缺失时返回错误。
pub fn expand_for_copy_in(
    template: &str,
    style_map: &StyleMap,
    sibling_modules: &[&str],
) -> Result<String, String> {
    let normalized = template.replace("\r\n", "\n");
    let (prod, _) = split_prod_and_test_tail(&normalized);
    let expanded = expand_recipes_in_source(prod, style_map)?;
    let rewritten = rewrite_internal_paths_to_facade(&expanded, sibling_modules);
    Ok(format!("{}\n", rewritten.trim_end()))
}

/// 扫描模板生产段中所有 `recipe!(...)` 引用的 `cn-*` 钩子名。
#[must_use]
pub fn collect_template_hooks(template: &str) -> BTreeSet<String> {
    let normalized = template.replace("\r\n", "\n");
    let (prod, _) = split_prod_and_test_tail(&normalized);
    let mut hooks = BTreeSet::new();
    let mut cursor = 0usize;
    while let Some(span) = find_next_recipe_string(prod, cursor) {
        for tok in prod[span.str_start..span.str_end].split_whitespace() {
            if is_valid_cn_hook(tok) {
                hooks.insert(tok.to_owned());
            }
        }
        cursor = span.close_paren;
    }
    hooks
}

struct RecipeStringSpan {
    str_start: usize,
    str_end: usize,
    close_paren: usize,
}

fn expand_recipes_in_source(source: &str, style_map: &StyleMap) -> Result<String, String> {
    let mut out = String::with_capacity(source.len() + 2048);
    let mut cursor = 0usize;
    while let Some(span) = find_next_recipe_string(source, cursor) {
        out.push_str(&source[cursor..span.str_start]);
        let raw_literal = &source[span.str_start..span.str_end];
        let expanded = expand_class_tokens(raw_literal, style_map)?;
        out.push_str(&expanded);
        out.push_str(&source[span.str_end..span.close_paren]);
        cursor = span.close_paren;
    }
    out.push_str(&source[cursor..]);
    Ok(out)
}

fn expand_class_tokens(raw: &str, style_map: &StyleMap) -> Result<String, String> {
    let mut expanded_tokens = Vec::new();
    for tok in raw.split_whitespace() {
        if is_valid_cn_hook(tok) {
            let classes = style_map.get(tok).ok_or_else(|| {
                format!("风格 `{}` 缺少必需的 `.{tok}` 样式钩子定义", style_map.name)
            })?;
            expanded_tokens.push(classes);
        } else {
            expanded_tokens.push(tok);
        }
    }
    Ok(expanded_tokens.join(" "))
}

/// 定位下一处 `recipe!(... "...")` 调用中的字符串字面量内容起止位置（跳过注释、普通/原始字符串与字符字面量）。
fn find_next_recipe_string(source: &str, from: usize) -> Option<RecipeStringSpan> {
    let bytes = source.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        // 跳过行注释
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // 跳过可嵌套块注释 `/* ... */`
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i = skip_block_comment(bytes, i);
            continue;
        }
        // 跳过原始字符串 `r#"..."#` / `br#"..."#` / `cr#"..."#`
        if matches!(bytes[i], b'r' | b'b' | b'c')
            && (i == 0 || !is_ident_byte(bytes[i - 1]))
            && let Some(end) = try_skip_raw_string(bytes, i)
        {
            i = end;
            continue;
        }
        // 跳过字符/字节字面量（如 `'"'`、`b'"'`、`'\''`），不误伤生命周期 `'static`/`'a`
        if bytes[i] == b'\''
            && let Some(end) = try_skip_char_literal(bytes, i)
        {
            i = end;
            continue;
        }
        // 跳过普通字符串
        if bytes[i] == b'"' {
            i = skip_quoted_string(bytes, i);
            continue;
        }
        if source[i..].starts_with("recipe!") {
            let prev_ident = i > 0 && is_ident_byte(bytes[i - 1]);
            if !prev_ident {
                let mut j = i + "recipe!".len();
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'(' {
                    j += 1;
                    // 跳过可选的 `root = ...;`
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if source[j..].starts_with("root")
                        && let Some(semi_rel) = source[j..].find(';')
                    {
                        j += semi_rel + 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                    }
                    if j < bytes.len() && bytes[j] == b'"' {
                        let str_start = j + 1;
                        let after_quote = skip_quoted_string(bytes, j);
                        let str_end = after_quote.saturating_sub(1);
                        let mut k = after_quote;
                        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        if k < bytes.len() && bytes[k] == b')' {
                            return Some(RecipeStringSpan {
                                str_start,
                                str_end,
                                close_paren: k + 1,
                            });
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn skip_quoted_string(bytes: &[u8], quote_pos: usize) -> usize {
    let mut i = quote_pos + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'"' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_block_comment(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    let mut depth = 1usize;
    while i + 1 < bytes.len() && depth > 0 {
        if bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    if depth > 0 { bytes.len() } else { i }
}

fn try_skip_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    if matches!(bytes[i], b'b' | b'c') {
        i += 1;
    }
    if bytes.get(i) != Some(&b'r') {
        return None;
    }
    i += 1;
    let mut hashes = 0usize;
    while bytes.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"'
            && bytes
                .get(i + 1..i + 1 + hashes)
                .is_some_and(|slice| slice.iter().all(|b| *b == b'#'))
        {
            return Some(i + 1 + hashes);
        }
        i += 1;
    }
    Some(bytes.len())
}

fn try_skip_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let next = *bytes.get(start + 1)?;
    if next == b'\\' {
        let mut i = start + 2;
        while i < bytes.len() && i < start + 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            if bytes[i] == b'\n' {
                return None;
            }
            i += 1;
        }
        None
    } else if next != b'\'' && next != b'\n' {
        // 单 UTF-8 标量字符后紧跟闭合 `'`；生命周期 `'static` 在下一字节不会是 `'`。
        let mut i = start + 1;
        // 跳过单个 UTF-8 字符（1..=4 字节）
        let width = if next < 0x80 {
            1
        } else if next & 0xE0 == 0xC0 {
            2
        } else if next & 0xF0 == 0xE0 {
            3
        } else {
            4
        };
        i += width;
        if bytes.get(i) == Some(&b'\'') {
            Some(i + 1)
        } else {
            None
        }
    } else {
        None
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// 在顶层 `#[cfg(...test...)]\nmod tests` 边界切分生产代码与 crate 内部测试模块。
fn split_prod_and_test_tail(source: &str) -> (&str, &str) {
    let mut offset = 0usize;
    let mut lines = source.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.starts_with("#[cfg(")
            && trimmed.contains("test")
            && let Some(next_line) = lines.peek()
            && next_line.trim_start().starts_with("mod tests")
        {
            return (&source[..offset], &source[offset..]);
        }
        offset += line.len();
    }
    (source, "")
}

/// 将内部 crate 导入、宏根与兄弟模块路径改写为公开 `zenui` facade 路径。
fn rewrite_internal_paths_to_facade(source: &str, sibling_modules: &[&str]) -> String {
    let mut text = source.to_owned();

    // 1. 移除内部宏根配置
    text = text.replace("#[component(root = ::zenui_runtime)]", "#[component]");
    text = text.replace("view! { root = ::zenui_runtime; ", "view! { ");
    text = text.replace("recipe!(root = ::zenui_runtime; ", "recipe!(");
    // 多行宏根行移除（含前导缩进）
    let mut filtered_lines = Vec::new();
    for line in text.lines() {
        if line.trim() == "root = ::zenui_runtime;" {
            continue;
        }
        filtered_lines.push(line);
    }
    text = filtered_lines.join("\n");

    // 2. 按标识符左边界重写内部 crate 路径为公开 facade 路径（避免误伤 `my_zenui_ui::` 等前缀）
    text = replace_path_prefix(&text, "zenui_macro::", "zenui::");
    text = replace_path_prefix(&text, "zenui_runtime::", "zenui::");
    text = replace_path_prefix(&text, "zenui_view::", "zenui::view::");
    text = replace_path_prefix(&text, "zenui_style::", "zenui::style::");
    text = replace_path_prefix(&text, "zenui_ui::", "zenui::ui::");

    // 3. 兄弟组件 `crate::<module>::` -> `super::<module>::`
    for sib in sibling_modules {
        text = replace_path_prefix(
            &text,
            &format!("crate::{sib}::"),
            &format!("super::{sib}::"),
        );
    }

    // 4. 文档注释中可能指向 crate 根的跨组件引用降级为普通代码标注，避免拷贝单个组件时 rustdoc 断链
    text = text.replace("[`crate::Button`]", "`Button`");

    // 5. 移除内部宏根注释提示（保留 #[allow(unused_imports)] 以防未来需要）
    text = text.replace(
        "reason = \"the component macro rewrites the signature to the configured macro root\"",
        "reason = \"the component macro rewrites the signature to the facade root\"",
    );

    text
}

fn replace_path_prefix(source: &str, needle: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let bytes = source.as_bytes();
    let mut cursor = 0usize;
    while let Some(rel) = source[cursor..].find(needle) {
        let pos = cursor + rel;
        let preceded_by_ident = pos > 0 && is_ident_byte(bytes[pos - 1]);
        out.push_str(&source[cursor..pos]);
        if preceded_by_ident {
            out.push_str(needle);
        } else {
            out.push_str(replacement);
        }
        cursor = pos + needle.len();
    }
    out.push_str(&source[cursor..]);
    out
}
