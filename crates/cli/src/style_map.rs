//! 单源 `style-*.css`（`.cn-* { @apply ...; }`）与 `zenui-adapt.toml` 宿主机解析器。
//!
//! 负责把上游格式的 `.cn-*` 样式规则表解析为确定性 `BTreeMap<String, String>`，并按
//! `zenui-adapt.toml` 声明的选择器标签映射（`svg -> icon`、`img -> image`、`input -> text-input`）
//! 与物理→逻辑 RTL 前缀映射改写工具类，供托管同步与 `zenui add` 共享。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// 桌面确定性适配规则（来自 `registry/styles/zenui-adapt.toml`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdaptRules {
    /// 任意变体方括号内的元素标签改写（例如 `svg -> icon`）。
    pub selector_tags: BTreeMap<String, String>,
    /// 非任意值工具类核心的物理→逻辑前缀改写（例如 `pl- -> ps-`）。
    pub logical_prefixes: BTreeMap<String, String>,
}

impl AdaptRules {
    /// 从指定 TOML 文件加载桌面适配规则。
    ///
    /// # Errors
    ///
    /// 文件读取失败或出现未知节/畸形键值对时返回错误。
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|err| format!("无法读取桌面适配规则 {}：{err}", path.display()))?;
        Self::parse(&raw).map_err(|err| format!("解析桌面适配规则 {} 失败：{err}", path.display()))
    }

    /// 解析简单双节 TOML 文本（仅允许 `[selector_tags]` 与 `[logical_prefixes]`）。
    ///
    /// # Errors
    ///
    /// 存在无法识别的节名或非法键值行时返回错误。
    pub fn parse(input: &str) -> Result<Self, String> {
        enum Section {
            None,
            SelectorTags,
            LogicalPrefixes,
        }
        let mut rules = Self::default();
        let mut section = Section::None;

        for (idx, raw_line) in input.lines().enumerate() {
            let line_no = idx + 1;
            let stripped = strip_toml_comment(raw_line).trim();
            if stripped.is_empty() {
                continue;
            }
            if let Some(header) = stripped.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = match header.trim() {
                    "selector_tags" => Section::SelectorTags,
                    "logical_prefixes" => Section::LogicalPrefixes,
                    other => {
                        return Err(format!("第 {line_no} 行出现未知节 `[{other}]`"));
                    }
                };
                continue;
            }
            let Some((raw_key, raw_val)) = stripped.split_once('=') else {
                return Err(format!("第 {line_no} 行不是合法的 `key = \"value\"` 声明"));
            };
            let key = unquote_toml_token(raw_key.trim())
                .ok_or_else(|| format!("第 {line_no} 行键格式非法"))?;
            let val = unquote_toml_string(raw_val.trim())
                .ok_or_else(|| format!("第 {line_no} 行值必须是双引号字符串"))?;
            match section {
                Section::SelectorTags => {
                    rules.selector_tags.insert(key, val);
                }
                Section::LogicalPrefixes => {
                    rules.logical_prefixes.insert(key, val);
                }
                Section::None => {
                    return Err(format!("第 {line_no} 行键值出现在任何节头之前"));
                }
            }
        }
        Ok(rules)
    }

    /// 对单条 Tailwind 工具类候选应用桌面选择器标签与逻辑 RTL 前缀规范化。
    #[must_use]
    pub fn adapt_token(&self, token: &str) -> String {
        let mut adapted = if self.selector_tags.is_empty() || !token.contains('[') {
            token.to_owned()
        } else {
            rewrite_bracket_selector_tags(token, &self.selector_tags)
        };
        if !self.logical_prefixes.is_empty() {
            adapted = rewrite_logical_prefix(&adapted, &self.logical_prefixes);
        }
        adapted
    }

    /// 对空格分隔的工具类串逐 token 规范化并保持原始顺序（保留带引号/括号任意值完整性）。
    #[must_use]
    pub fn adapt_class_list(&self, classes: &str) -> String {
        let tokens = split_whitespace_aware("adapt_class_list", classes)
            .unwrap_or_else(|_| classes.split_whitespace().collect());
        let mut out = Vec::with_capacity(tokens.len());
        for tok in tokens {
            out.push(self.adapt_token(tok));
        }
        out.join(" ")
    }
}

/// 解析后的 `.cn-*` 风格映射表。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyleMap {
    /// 风格显示名（如 `"nova"`、`"maia"` 或自定义文件名）。
    pub name: String,
    /// `cn-*` 钩子名到规范化 Tailwind 工具类串的确定性映射。
    pub hooks: BTreeMap<String, String>,
}

impl StyleMap {
    /// 从 `.css` 文件加载风格映射并应用 `adapt` 规则。
    ///
    /// # Errors
    ///
    /// 文件读取或 CSS `.cn-* { @apply ...; }` 语法解析失败时返回错误。
    pub fn load(name: impl Into<String>, path: &Path, adapt: &AdaptRules) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|err| format!("无法读取风格文件 {}：{err}", path.display()))?;
        Self::parse(name, &raw, adapt)
            .map_err(|err| format!("解析风格文件 {} 失败：{err}", path.display()))
    }

    /// 解析 CSS 风格文本并应用 `adapt` 规则。
    ///
    /// 支持 `/* ... */` 块注释、逗号分隔多选择器（`.cn-a, .cn-b { ... }`）、
    /// 单块内多条 `@apply ...;` 语句以及后发同名规则覆写。
    ///
    /// # Errors
    ///
    /// 花括号不配对、选择器为空、存在非 `.cn-*` 选择器或块内包含非 `@apply` 声明时返回错误。
    pub fn parse(name: impl Into<String>, css: &str, adapt: &AdaptRules) -> Result<Self, String> {
        let clean = strip_css_comments(css)?;
        let mut hooks = BTreeMap::new();
        let bytes = clean.as_bytes();
        let mut pos = 0usize;

        while pos < bytes.len() {
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            let Some(open_rel) = clean[pos..].find('{') else {
                return Err(format!(
                    "样式末尾存在未闭合的选择器：`{}`",
                    clean[pos..].trim()
                ));
            };
            let open = pos + open_rel;
            let selector_raw = clean[pos..open].trim();
            if selector_raw.is_empty() {
                return Err("存在空选择器的样式块".to_owned());
            }

            let close = find_matching_brace(&clean, open)
                .ok_or_else(|| format!("选择器 `{selector_raw}` 的样式块缺少闭合 `}}`"))?;
            let body = &clean[open + 1..close];
            let classes = parse_apply_body(selector_raw, body, adapt)?;

            for sel in selector_raw.split(',') {
                let sel = sel.trim();
                let Some(hook) = sel.strip_prefix('.') else {
                    return Err(format!("风格文件仅支持 `.cn-*` 类选择器，发现 `{sel}`"));
                };
                if !is_valid_cn_hook(hook) {
                    return Err(format!(
                        "风格文件选择器必须以 `.cn-` 开头且仅含 `[a-z0-9-]`，发现 `{sel}`"
                    ));
                }
                hooks.insert(hook.to_owned(), classes.clone());
            }
            pos = close + 1;
        }

        Ok(Self {
            name: name.into(),
            hooks,
        })
    }

    /// 查找某个 `cn-*` 钩子的展开工具类串。
    #[must_use]
    pub fn get(&self, hook: &str) -> Option<&str> {
        self.hooks.get(hook).map(String::as_str)
    }

    /// 按自定义覆盖表合并到基础风格（用于用户部分覆盖 custom.css）。
    #[must_use]
    pub fn with_overrides(&self, overrides: &Self, merged_name: impl Into<String>) -> Self {
        let mut hooks = self.hooks.clone();
        for (k, v) in &overrides.hooks {
            hooks.insert(k.clone(), v.clone());
        }
        Self {
            name: merged_name.into(),
            hooks,
        }
    }
}

/// 判断一个工具类 token 是否为 `cn-*` 语义钩子。
#[must_use]
pub fn is_valid_cn_hook(token: &str) -> bool {
    token.starts_with("cn-")
        && token.len() > 3
        && token
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn parse_apply_body(selector: &str, body: &str, adapt: &AdaptRules) -> Result<String, String> {
    let mut tokens = Vec::new();
    for raw_stmt in split_css_statements(selector, body)? {
        let stmt = raw_stmt.trim();
        if stmt.is_empty() {
            continue;
        }
        let Some(rest) = stmt.strip_prefix("@apply") else {
            return Err(format!(
                "规则 `{selector}` 内仅允许 `@apply` 语句，发现 `{stmt}`"
            ));
        };
        if !rest.starts_with(char::is_whitespace) {
            return Err(format!(
                "规则 `{selector}` 中的 `@apply` 后缺少空白分隔：`{stmt}`"
            ));
        }
        for tok in split_whitespace_aware(selector, rest)? {
            tokens.push(adapt.adapt_token(tok));
        }
    }
    if tokens.is_empty() {
        return Err(format!("规则 `{selector}` 未声明任何 `@apply` 工具类"));
    }
    Ok(tokens.join(" "))
}

/// 按顶层 `;` 切分样式块语句，忽略单双引号、方括号与圆括号内的 `;`（例如 `content-['a;b']`）。
fn split_css_statements<'a>(selector: &str, body: &'a str) -> Result<Vec<&'a str>, String> {
    let bytes = body.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut sq = 0usize;
    let mut par = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i = (i + 2).min(bytes.len());
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'[' if !in_single && !in_double => sq += 1,
            b']' if !in_single && !in_double => {
                sq = sq
                    .checked_sub(1)
                    .ok_or_else(|| format!("规则 `{selector}` 包含未匹配的 `]`"))?;
            }
            b'(' if !in_single && !in_double => par += 1,
            b')' if !in_single && !in_double => {
                par = par
                    .checked_sub(1)
                    .ok_or_else(|| format!("规则 `{selector}` 包含未匹配的 `)`"))?;
            }
            b';' if !in_single && !in_double && sq == 0 && par == 0 => {
                parts.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if in_single || in_double || sq != 0 || par != 0 {
        return Err(format!("规则 `{selector}` 内存在未闭合的引号或括号"));
    }
    parts.push(&body[start..]);
    Ok(parts)
}

/// 按顶层空白切分 `@apply` 候选列表，保留带引号/括号任意值完整性。
pub(crate) fn split_whitespace_aware<'a>(
    selector: &str,
    input: &'a str,
) -> Result<Vec<&'a str>, String> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut sq = 0usize;
    let mut par = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            if start.is_none() {
                start = Some(i);
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if !in_single && !in_double && sq == 0 && par == 0 && b.is_ascii_whitespace() {
            if let Some(s) = start.take() {
                out.push(&input[s..i]);
            }
            i += 1;
            continue;
        }
        if start.is_none() {
            start = Some(i);
        }
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'[' if !in_single && !in_double => sq += 1,
            b']' if !in_single && !in_double => {
                sq = sq
                    .checked_sub(1)
                    .ok_or_else(|| format!("规则 `{selector}` 包含未匹配的 `]`"))?;
            }
            b'(' if !in_single && !in_double => par += 1,
            b')' if !in_single && !in_double => {
                par = par
                    .checked_sub(1)
                    .ok_or_else(|| format!("规则 `{selector}` 包含未匹配的 `)`"))?;
            }
            _ => {}
        }
        i += 1;
    }
    if in_single || in_double || sq != 0 || par != 0 {
        return Err(format!("规则 `{selector}` 内存在未闭合的引号或括号"));
    }
    if let Some(s) = start {
        out.push(&input[s..]);
    }
    Ok(out)
}

fn strip_css_comments(input: &str) -> Result<String, String> {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while i < bytes.len() {
        if !in_single
            && !in_double
            && i + 1 < bytes.len()
            && bytes[i] == b'/'
            && bytes[i + 1] == b'*'
        {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("CSS 块注释 `/*` 未闭合".to_owned());
            }
            out.push(' ');
            continue;
        }
        if bytes[i] == b'\\' {
            out.push('\\');
            i += 1;
            if i < bytes.len() {
                let ch = input[i..].chars().next().expect("valid utf-8 boundary");
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            _ => {}
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    Ok(out)
}

fn find_matching_brace(text: &str, open_pos: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = open_pos;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i = (i + 2).min(bytes.len());
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'{' if !in_single && !in_double => depth += 1,
            b'}' if !in_single && !in_double => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quote = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quote => escaped = true,
            '"' => in_quote = !in_quote,
            '#' if !in_quote => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_token(raw: &str) -> Option<String> {
    if raw.starts_with('"') {
        unquote_toml_string(raw)
    } else if !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Some(raw.to_owned())
    } else {
        None
    }
}

fn unquote_toml_string(raw: &str) -> Option<String> {
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                _ => return None,
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// 仅对选择器类变体片段（如 `[...]`、`has-[...]`、`not-[...]`、`in-[...]`、`is-[...]`、
/// `where-[...]`、`group-[...]`、`peer-[...]` 等）的最外层方括号执行元素标签替换
///（`svg -> icon`、`img -> image`、`input -> text-input`），绝不触碰 `data-[...]`、
/// `aria-[...]`、引号字符串内容或工具类核心任意值（例如 `bg-[url(img.png)]`）。
fn rewrite_bracket_selector_tags(token: &str, map: &BTreeMap<String, String>) -> String {
    let (variants, core) = split_variant_segments(token);
    if variants.is_empty() {
        return token.to_owned();
    }
    let mut out = String::with_capacity(token.len() + 8);
    for seg in variants {
        if let Some(open_sq) = find_unescaped_open_bracket(seg)
            && is_selector_variant_prefix(&seg[..open_sq])
        {
            out.push_str(&rewrite_selector_variant_segment(seg, map));
        } else {
            out.push_str(seg);
        }
        out.push(':');
    }
    out.push_str(core);
    out
}

fn find_unescaped_open_bracket(seg: &str) -> Option<usize> {
    let bytes = seg.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'[' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_selector_variant_prefix(prefix: &str) -> bool {
    matches!(
        prefix,
        "" | "has-"
            | "not-"
            | "in-"
            | "is-"
            | "where-"
            | "group-"
            | "peer-"
            | "group-has-"
            | "peer-has-"
            | "in-has-"
            | "not-has-"
            | "group-not-"
            | "peer-not-"
            | "in-not-"
    )
}

fn rewrite_selector_variant_segment(seg: &str, map: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(seg.len() + 8);
    let bytes = seg.as_bytes();
    let mut i = 0usize;
    let mut bracket_depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            out.push('\\');
            i += 1;
            if i < bytes.len() {
                let ch = seg[i..].chars().next().expect("valid utf-8");
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        match bytes[i] {
            b'\'' if !in_double => {
                in_single = !in_single;
                out.push('\'');
                i += 1;
            }
            b'"' if !in_single => {
                in_double = !in_double;
                out.push('"');
                i += 1;
            }
            b'[' if !in_single && !in_double => {
                bracket_depth += 1;
                out.push('[');
                i += 1;
            }
            b']' if !in_single && !in_double => {
                bracket_depth = bracket_depth.saturating_sub(1);
                out.push(']');
                i += 1;
            }
            // 仅在顶层 `[...]` 选择器上下文（depth == 1 且不在引号内）改写标签名；
            // `_` 在 Tailwind 任意选择器中是后代空白组合符，绝不并入标签词。
            b if bracket_depth == 1 && !in_single && !in_double && b.is_ascii_alphabetic() => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
                    i += 1;
                }
                let word = &seg[start..i];
                let prev = if start > 0 {
                    Some(bytes[start - 1])
                } else {
                    None
                };
                let next = bytes.get(i).copied();
                // 仅当该词位于 CSS 组合器/起始位之后且不紧跟 `=`（属性名）或 `(`（函数名）时视为标签。
                let is_tag_start =
                    matches!(prev, Some(b'[' | b'_' | b'>' | b'+' | b'~' | b'(' | b','));
                let is_tag_end = matches!(
                    next,
                    Some(
                        b']' | b':' | b'[' | b'.' | b'#' | b')' | b'_' | b'>' | b'+' | b'~' | b','
                    )
                );
                if is_tag_start
                    && is_tag_end
                    && let Some(replacement) = map.get(word)
                {
                    out.push_str(replacement);
                } else {
                    out.push_str(word);
                }
            }
            _ => {
                let ch = seg[i..].chars().next().expect("valid utf-8");
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

fn rewrite_logical_prefix(token: &str, map: &BTreeMap<String, String>) -> String {
    let (prefix, core) = split_variant_prefix(token);
    if core.starts_with('[') {
        return token.to_owned();
    }
    let (neg, body) = match core.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", core),
    };
    for (from, to) in map {
        if let Some(rest) = body.strip_prefix(from.as_str()) {
            return format!("{prefix}{neg}{to}{rest}");
        }
    }
    token.to_owned()
}

fn split_variant_segments(tok: &str) -> (Vec<&str>, &str) {
    let bytes = tok.as_bytes();
    let mut variants = Vec::new();
    let mut start = 0usize;
    let mut sq = 0usize;
    let mut par = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'[' if !in_single && !in_double => sq += 1,
            b']' if !in_single && !in_double => sq = sq.saturating_sub(1),
            b'(' if !in_single && !in_double => par += 1,
            b')' if !in_single && !in_double => par = par.saturating_sub(1),
            b':' if !in_single && !in_double && sq == 0 && par == 0 => {
                variants.push(&tok[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    (variants, &tok[start..])
}

fn split_variant_prefix(tok: &str) -> (&str, &str) {
    let bytes = tok.as_bytes();
    let mut sq = 0usize;
    let mut par = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut last_colon = None;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'[' if !in_single && !in_double => sq += 1,
            b']' if !in_single && !in_double => sq = sq.saturating_sub(1),
            b'(' if !in_single && !in_double => par += 1,
            b')' if !in_single && !in_double => par = par.saturating_sub(1),
            b':' if !in_single && !in_double && sq == 0 && par == 0 => last_colon = Some(i),
            _ => {}
        }
        i += 1;
    }
    match last_colon {
        Some(idx) => (&tok[..=idx], &tok[idx + 1..]),
        None => ("", tok),
    }
}
