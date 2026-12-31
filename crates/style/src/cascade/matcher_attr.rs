//! 属性选择器（WHATWG HTML 大小写规则 + KMP 线性子串匹配）、RFC 4647 `:lang()` 扩展语言范围匹配与纯局部复合选择器求值。

use zenui_css_value_parse::selector::{
    AttrCaseSensitivity, AttrMatcher, AttributeSelector, ComplexSelector, CompoundSelector,
    ElementSelector, PseudoClass, SimpleSelector,
};

use super::facts::{Environment, NodeFacts, PseudoStateFlags};
use super::facts_index::{ClassIndex, has_class_for_node};

/// 单次选择器匹配允许的最大节点访问/回溯步数，防止极端深树或病态组合符链引发 DoS。
pub(super) const MAX_MATCH_STEPS: usize = 65_536;

pub(super) struct MatchBudget {
    pub(super) remaining: usize,
    pub(super) exhausted: bool,
}

impl MatchBudget {
    pub(super) const fn new() -> Self {
        Self {
            remaining: MAX_MATCH_STEPS,
            exhausted: false,
        }
    }

    pub(super) fn take_step(&mut self) -> bool {
        if self.remaining == 0 {
            self.exhausted = true;
            return false;
        }
        self.remaining -= 1;
        true
    }
}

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

pub(crate) fn element_matches_tag(sel: Option<&ElementSelector>, tag: &str) -> bool {
    match sel {
        None | Some(ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal) => true,
        Some(ElementSelector::Tag(t) | ElementSelector::AnyNamespaceTag(t)) => {
            t.eq_ignore_ascii_case(tag)
        }
        Some(ElementSelector::NoNamespaceUniversal | ElementSelector::NoNamespaceTag(_)) => false,
    }
}

/// 纯局部复合选择器单一求值入口（供 [`TreeRelationFacts`](super::deps::TreeRelationFacts)
/// 与选择器引擎共享，杜绝双份实现分叉）。
pub(crate) fn match_local_compound(
    compound: &CompoundSelector,
    node: &NodeFacts,
    class_index: Option<&ClassIndex>,
    _env: &Environment,
) -> bool {
    let mut budget = MatchBudget::new();
    match_local_compound_budget(compound, node, class_index, &mut budget) && !budget.exhausted
}

fn match_local_compound_budget(
    root: &CompoundSelector,
    node: &NodeFacts,
    class_index: Option<&ClassIndex>,
    budget: &mut MatchBudget,
) -> bool {
    enum Frame<'a> {
        And(&'a CompoundSelector, usize),
        Or {
            list: &'a [ComplexSelector],
            idx: usize,
            negate: bool,
        },
    }
    if !budget.take_step() || !element_matches_tag(root.element.as_ref(), &node.tag) {
        return false;
    }
    let mut stack = vec![Frame::And(root, 0)];
    let mut last = true;
    while let Some(top) = stack.last_mut() {
        match top {
            Frame::And(comp, idx) => {
                if !last || budget.exhausted {
                    last = false;
                    stack.pop();
                    continue;
                }
                let mut pushed = false;
                let mut failed = false;
                while *idx < comp.simples.len() {
                    if !budget.take_step() {
                        failed = true;
                        break;
                    }
                    let simple = &comp.simples[*idx];
                    *idx += 1;
                    match simple {
                        SimpleSelector::Nesting => {
                            failed = true;
                            break;
                        }
                        SimpleSelector::Class(c) => {
                            if !has_class_for_node(node, class_index, c) {
                                failed = true;
                                break;
                            }
                        }
                        SimpleSelector::Id(id) => {
                            if node.effective_id() != Some(id.as_str()) {
                                failed = true;
                                break;
                            }
                        }
                        SimpleSelector::Attribute(attr) => {
                            if !attr_matches_node(attr, node) {
                                failed = true;
                                break;
                            }
                        }
                        SimpleSelector::PseudoClass(pc) => match pc {
                            PseudoClass::Not(list) => {
                                stack.push(Frame::Or {
                                    list,
                                    idx: 0,
                                    negate: true,
                                });
                                last = false;
                                pushed = true;
                                break;
                            }
                            PseudoClass::Is(list) | PseudoClass::Where(list) => {
                                stack.push(Frame::Or {
                                    list,
                                    idx: 0,
                                    negate: false,
                                });
                                last = false;
                                pushed = true;
                                break;
                            }
                            PseudoClass::HostSelector(inner) => {
                                if !node.states.contains(PseudoStateFlags::HOST)
                                    || !budget.take_step()
                                    || !element_matches_tag(inner.element.as_ref(), &node.tag)
                                {
                                    failed = true;
                                    break;
                                }
                                stack.push(Frame::And(inner, 0));
                                last = true;
                                pushed = true;
                                break;
                            }
                            PseudoClass::AnyLink => {
                                if !node_is_hyperlink(node) {
                                    failed = true;
                                    break;
                                }
                            }
                            PseudoClass::Link => {
                                if !node_is_hyperlink(node)
                                    || node.states.contains(PseudoStateFlags::VISITED)
                                {
                                    failed = true;
                                    break;
                                }
                            }
                            PseudoClass::Defined => {
                                if !node_is_defined(node) {
                                    failed = true;
                                    break;
                                }
                            }
                            PseudoClass::Vendor(_) => {
                                failed = true;
                                break;
                            }
                            other => {
                                if !pseudo_state_flag(other)
                                    .is_some_and(|flag| node.states.contains(flag))
                                {
                                    failed = true;
                                    break;
                                }
                            }
                        },
                    }
                }
                if !pushed {
                    last = !failed && !budget.exhausted;
                    stack.pop();
                }
            }
            Frame::Or { list, idx, negate } => {
                let negate = *negate;
                if budget.exhausted {
                    last = false;
                    stack.pop();
                    continue;
                }
                if last {
                    last = !negate;
                    stack.pop();
                    continue;
                }
                let mut next_head = None;
                while *idx < list.len() {
                    let branch = &list[*idx];
                    *idx += 1;
                    if branch.tail.is_empty()
                        && branch.head.pseudo_element.is_none()
                        && budget.take_step()
                        && element_matches_tag(branch.head.element.as_ref(), &node.tag)
                    {
                        next_head = Some(&branch.head);
                        break;
                    }
                }
                if let Some(head) = next_head {
                    stack.push(Frame::And(head, 0));
                    last = true;
                } else {
                    last = !budget.exhausted && negate;
                    stack.pop();
                }
            }
        }
    }
    last && !budget.exhausted
}

pub(crate) fn pseudo_state_flag(pc: &PseudoClass) -> Option<PseudoStateFlags> {
    match pc {
        PseudoClass::Hover => Some(PseudoStateFlags::HOVER),
        PseudoClass::Focus => Some(PseudoStateFlags::FOCUS),
        PseudoClass::FocusVisible => Some(PseudoStateFlags::FOCUS_VISIBLE),
        PseudoClass::FocusWithin => Some(PseudoStateFlags::FOCUS_WITHIN),
        PseudoClass::Active => Some(PseudoStateFlags::ACTIVE),
        PseudoClass::Disabled => Some(PseudoStateFlags::DISABLED),
        PseudoClass::Enabled => Some(PseudoStateFlags::ENABLED),
        PseudoClass::Checked => Some(PseudoStateFlags::CHECKED),
        PseudoClass::Indeterminate => Some(PseudoStateFlags::INDETERMINATE),
        PseudoClass::PlaceholderShown => Some(PseudoStateFlags::PLACEHOLDER_SHOWN),
        PseudoClass::Autofill => Some(PseudoStateFlags::AUTOFILL),
        PseudoClass::Optional => Some(PseudoStateFlags::OPTIONAL),
        PseudoClass::Required => Some(PseudoStateFlags::REQUIRED),
        PseudoClass::Valid => Some(PseudoStateFlags::VALID),
        PseudoClass::Invalid => Some(PseudoStateFlags::INVALID),
        PseudoClass::UserValid => Some(PseudoStateFlags::USER_VALID),
        PseudoClass::UserInvalid => Some(PseudoStateFlags::USER_INVALID),
        PseudoClass::InRange => Some(PseudoStateFlags::IN_RANGE),
        PseudoClass::OutOfRange => Some(PseudoStateFlags::OUT_OF_RANGE),
        PseudoClass::ReadOnly => Some(PseudoStateFlags::READ_ONLY),
        PseudoClass::ReadWrite => Some(PseudoStateFlags::READ_WRITE),
        PseudoClass::Target => Some(PseudoStateFlags::TARGET),
        PseudoClass::Link => Some(PseudoStateFlags::LINK),
        PseudoClass::Visited => Some(PseudoStateFlags::VISITED),
        PseudoClass::Inert => Some(PseudoStateFlags::INERT),
        PseudoClass::Open => Some(PseudoStateFlags::OPEN),
        PseudoClass::PopoverOpen => Some(PseudoStateFlags::POPOVER_OPEN),
        PseudoClass::Defined => Some(PseudoStateFlags::DEFINED),
        PseudoClass::Modal => Some(PseudoStateFlags::MODAL),
        PseudoClass::Fullscreen => Some(PseudoStateFlags::FULLSCREEN),
        PseudoClass::Default => Some(PseudoStateFlags::DEFAULT_STATE),
        PseudoClass::Host => Some(PseudoStateFlags::HOST),
        PseudoClass::Scope => Some(PseudoStateFlags::SCOPE),
        PseudoClass::Root => Some(PseudoStateFlags::ROOT),
        _ => None,
    }
}

/// HTML 超链接判定：`<a href>`、`<area href>` 或显式 `LINK`/`VISITED` 状态位（`<link href>` 不属于超链接）。
pub(super) fn node_is_hyperlink(node: &NodeFacts) -> bool {
    if node.states.contains(PseudoStateFlags::LINK)
        || node.states.contains(PseudoStateFlags::VISITED)
    {
        return true;
    }
    (node.tag.eq_ignore_ascii_case("a") || node.tag.eq_ignore_ascii_case("area"))
        && node.raw_attr("href").is_some()
}

/// HTML `:read-write` 判定（`:read-only` 在 `FULL_CASCADE` 下严格为其逻辑补集）。
///
/// `<input>` 与 `<textarea>` 的可编辑性仅由自身类型、`readonly` 与禁用状态决定，不回落到 `contenteditable`。
pub(super) fn node_is_read_write(
    node: &NodeFacts,
    resolved_contenteditable: bool,
    disabled_by_fieldset: bool,
) -> bool {
    if node.states.contains(PseudoStateFlags::READ_WRITE) {
        return true;
    }
    if node.states.contains(PseudoStateFlags::READ_ONLY) {
        return false;
    }
    let is_disabled = disabled_by_fieldset
        || node.raw_attr("disabled").is_some()
        || node.states.contains(PseudoStateFlags::DISABLED);
    if node.tag.eq_ignore_ascii_case("input") {
        let non_editable_type = node.raw_attr("type").is_some_and(|ty| {
            ty.eq_ignore_ascii_case("checkbox")
                || ty.eq_ignore_ascii_case("radio")
                || ty.eq_ignore_ascii_case("button")
                || ty.eq_ignore_ascii_case("submit")
                || ty.eq_ignore_ascii_case("reset")
                || ty.eq_ignore_ascii_case("image")
                || ty.eq_ignore_ascii_case("hidden")
                || ty.eq_ignore_ascii_case("file")
                || ty.eq_ignore_ascii_case("range")
                || ty.eq_ignore_ascii_case("color")
        });
        return !non_editable_type && !is_disabled && node.raw_attr("readonly").is_none();
    }
    if node.tag.eq_ignore_ascii_case("textarea") {
        return !is_disabled && node.raw_attr("readonly").is_none();
    }
    resolved_contenteditable
}

/// HTML `:defined` 判定：非自定义元素标签（含 8 个保留带连字符 MathML/SVG 标签）默认已定义，
/// 潜在自定义元素名仅在显式置位 `PseudoStateFlags::DEFINED` 时匹配。
pub(super) fn node_is_defined(node: &NodeFacts) -> bool {
    if node.states.contains(PseudoStateFlags::DEFINED) {
        return true;
    }
    let lower = node.tag.to_ascii_lowercase();
    let is_potential_custom = lower.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && lower.contains('-')
        && !matches!(
            lower.as_str(),
            "annotation-xml"
                | "color-profile"
                | "font-face"
                | "font-face-src"
                | "font-face-uri"
                | "font-face-format"
                | "font-face-name"
                | "missing-glyph"
        );
    !is_potential_custom
}
