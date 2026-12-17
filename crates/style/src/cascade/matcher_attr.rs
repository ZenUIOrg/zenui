//! 属性选择器（WHATWG HTML 大小写规则 + KMP 线性子串匹配）与 RFC 4647 `:lang()` 扩展语言范围匹配。

use zenui_css::selector::{AttrCaseSensitivity, AttrMatcher, AttributeSelector};

use super::facts::NodeFacts;

/// 校验元素 HTML `lang` 属性值是否满足 RFC 4647 子标签语法（`1*8ALPHA *("-" 1*8ALPHANUM)`），
/// 与 Chrome 158 `:lang()` 匹配边界保持一致（无命名空间 HTML `xml:lang` 不参与 `:lang()`）。
fn is_valid_rfc4647_lang_tag(lang: &str) -> bool {
    let mut subs = lang.split('-');
    let Some(first) = subs.next() else {
        return false;
    };
    if !(1..=8).contains(&first.len()) || !first.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    subs.all(|sub| (1..=8).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// 校验 `:lang(...)` 参数是否满足 RFC 4647 扩展语言范围语法（`(1*8ALPHA / "*") *("-" (1*8ALPHANUM / "*"))`）。
fn is_valid_rfc4647_extended_range(range: &str) -> bool {
    let mut subs = range.split('-');
    let Some(first) = subs.next() else {
        return false;
    };
    if first != "*"
        && (!(1..=8).contains(&first.len()) || !first.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return false;
    }
    subs.all(|sub| {
        sub == "*"
            || ((1..=8).contains(&sub.len()) && sub.bytes().all(|b| b.is_ascii_alphanumeric()))
    })
}

/// 按 RFC 4647 扩展语言范围过滤算法匹配 `:lang(...)`（ASCII 大小写不敏感，支持 `*` 与子标签跳过，
/// 单字符子标签阻断跳过；不做 IANA 注册表规范化或 extlang 改写，与 Chrome 158 行为一致）。
pub(crate) fn lang_matches_rfc4647(lang: &str, range: &str) -> bool {
    if !is_valid_rfc4647_lang_tag(lang) || !is_valid_rfc4647_extended_range(range) {
        return false;
    }
    let lang_subs: Vec<&str> = lang.split('-').collect();
    let range_subs: Vec<&str> = range.split('-').collect();
    if lang_subs.is_empty()
        || range_subs.is_empty()
        || lang_subs[0].is_empty()
        || range_subs[0].is_empty()
    {
        return false;
    }
    if range_subs[0] != "*" && !range_subs[0].eq_ignore_ascii_case(lang_subs[0]) {
        return false;
    }
    let mut li = 1usize;
    let mut ri = 1usize;
    while ri < range_subs.len() {
        let r = range_subs[ri];
        if r == "*" {
            ri += 1;
            continue;
        }
        if li >= lang_subs.len() {
            return false;
        }
        if r.eq_ignore_ascii_case(lang_subs[li]) {
            ri += 1;
            li += 1;
        } else if lang_subs[li].len() == 1 {
            return false;
        } else {
            li += 1;
        }
    }
    true
}

/// WHATWG HTML 标准规定的 46 个默认 ASCII 大小写不敏感属性值匹配列表（显式 `s` 修饰符仍强制区分大小写）。
fn is_html_case_insensitive_attr(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "accept"
            | "accept-charset"
            | "align"
            | "alink"
            | "axis"
            | "bgcolor"
            | "charset"
            | "checked"
            | "clear"
            | "codetype"
            | "color"
            | "compact"
            | "declare"
            | "defer"
            | "dir"
            | "direction"
            | "disabled"
            | "enctype"
            | "face"
            | "frame"
            | "hreflang"
            | "http-equiv"
            | "lang"
            | "language"
            | "link"
            | "media"
            | "method"
            | "multiple"
            | "nohref"
            | "noresize"
            | "noshade"
            | "nowrap"
            | "readonly"
            | "rel"
            | "rev"
            | "rules"
            | "scope"
            | "scrolling"
            | "selected"
            | "shape"
            | "target"
            | "text"
            | "type"
            | "valign"
            | "valuetype"
            | "vlink"
    )
}

/// 对单个节点事实求值 CSS 属性选择器（统一供完整选择器引擎、静态主体过滤与关系位集共用）。
pub(crate) fn attr_matches_node(attr: &AttributeSelector, node: &NodeFacts) -> bool {
    let Some(actual) = node.attr(&attr.name) else {
        return false;
    };
    let actual = actual.as_ref();
    let Some(ref matcher) = attr.matcher else {
        return true;
    };
    let case_insensitive = match attr.case_sensitivity {
        AttrCaseSensitivity::Insensitive => true,
        AttrCaseSensitivity::Sensitive => false,
        AttrCaseSensitivity::Default => is_html_case_insensitive_attr(&attr.name),
    };
    match matcher {
        AttrMatcher::Exact(expected) => {
            if case_insensitive {
                actual.eq_ignore_ascii_case(expected)
            } else {
                actual == expected
            }
        }
        AttrMatcher::Includes(word) => {
            // CSS Selectors 4：空白分隔词仅按 5 个 ASCII 空白字节切分与判定，NBSP / U+3000 / U+000B 属合法词内字符。
            if word.is_empty() || word.bytes().any(|b| b.is_ascii_whitespace()) {
                return false;
            }
            actual.split_ascii_whitespace().any(|tok| {
                if case_insensitive {
                    tok.eq_ignore_ascii_case(word)
                } else {
                    tok == word
                }
            })
        }
        AttrMatcher::Prefix(prefix) => {
            if prefix.is_empty() {
                return false;
            }
            if case_insensitive {
                actual
                    .get(..prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            } else {
                actual.starts_with(prefix.as_str())
            }
        }
        AttrMatcher::Suffix(suffix) => {
            if suffix.is_empty() {
                return false;
            }
            if case_insensitive {
                actual.len() >= suffix.len()
                    && actual
                        .get(actual.len() - suffix.len()..)
                        .is_some_and(|s| s.eq_ignore_ascii_case(suffix))
            } else {
                actual.ends_with(suffix.as_str())
            }
        }
        AttrMatcher::Substring(sub) => {
            if sub.is_empty() {
                return false;
            }
            if case_insensitive {
                contains_ascii_case_insensitive(actual, sub)
            } else {
                actual.contains(sub.as_str())
            }
        }
        AttrMatcher::DashMatch(prefix) => {
            let matches_prefix = if case_insensitive {
                actual.len() >= prefix.len()
                    && actual
                        .get(..prefix.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            } else {
                actual.starts_with(prefix.as_str())
            };
            matches_prefix
                && (actual.len() == prefix.len()
                    || actual.as_bytes().get(prefix.len()) == Some(&b'-'))
        }
    }
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    let nb = needle.as_bytes();
    if nb.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    if hb.len() < nb.len() {
        return false;
    }
    let first = nb[0].to_ascii_lowercase();
    if nb.len() == 1 {
        return hb.iter().any(|b| b.to_ascii_lowercase() == first);
    }
    // 使用 KMP 前缀函数按 ASCII 小写化字节线性匹配，避免最坏 O(N·M) 退化；
    // `to_ascii_lowercase` 仅映射 0x41..=0x5A，所有非 ASCII UTF-8 字节 (>= 0x80) 原样保留。
    let mut lps = vec![0usize; nb.len()];
    let mut len = 0usize;
    for i in 1..nb.len() {
        let cur = nb[i].to_ascii_lowercase();
        while len > 0 && nb[len].to_ascii_lowercase() != cur {
            len = lps[len - 1];
        }
        if nb[len].to_ascii_lowercase() == cur {
            len += 1;
            lps[i] = len;
        }
    }
    let mut matched = 0usize;
    for &b in hb {
        let cur = b.to_ascii_lowercase();
        while matched > 0 && nb[matched].to_ascii_lowercase() != cur {
            matched = lps[matched - 1];
        }
        if nb[matched].to_ascii_lowercase() == cur {
            matched += 1;
            if matched == nb.len() {
                return true;
            }
        }
    }
    false
}
