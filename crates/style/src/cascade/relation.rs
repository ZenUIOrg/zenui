//! 有界 256 位起关系事实位集与局部复合选择器驻留池。
//!
//! 单个节点上的纯局部复合选择器（不依赖自身祖先、兄弟或后代，如 `.group:hover`、
//! `:where(.peer):checked`、`[data-state="open"]`、`:checked`）在 `Parse` 阶段经规范化后
//! 驻留为紧凑 [`CompoundId`]：
//! - 0..256 位内联存于 `[u64; 4]`（零堆分配），256 位以上自动溢出到 `Box<[u64]>`；
//! - 驻留上限固定为 [`MAX_INTERNED_RELATION_COMPOUNDS`]，超限时在解析期返回
//!   [`RelationCapacityError`]，绝不 panic，且不污染既有全局池；
//! - 与 `PROP_INTERNER`、`VALUE_POOL` 配合固定锁序（`PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`）
//!   执行两阶段原子提交，确保整表任一错误发生时三池均零写入。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use zenui_css::selector::{
    AttrCaseSensitivity, AttrMatcher, AttrNamespace, AttributeSelector, ComplexSelector,
    CompoundSelector, ElementSelector, PseudoClass, SimpleSelector,
};

use super::facts::PseudoStateFlags;

/// 关系复合选择器位集的内联位数（4 × `u64` = 256 位，零堆分配）。
pub const INLINE_RELATION_BITS: usize = 256;

/// 全局关系复合选择器驻留池的硬上限；超出即返回解析期容量错误。
pub const MAX_INTERNED_RELATION_COMPOUNDS: usize = 4_096;

/// 内联字数（4 × 64 = 256 位）。
const INLINE_WORDS: usize = INLINE_RELATION_BITS / 64;

/// 驻留后的纯局部关系复合选择器标识（紧凑 2 字节，直接作 [`RelationBitset`] 位下标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompoundId(u16);

impl CompoundId {
    /// 位集中的 0-based 下标。
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub(crate) const fn from_index(idx: usize) -> Option<Self> {
        if idx < MAX_INTERNED_RELATION_COMPOUNDS && idx <= u16::MAX as usize {
            Some(Self(idx as u16))
        } else {
            None
        }
    }
}

/// 关系复合选择器驻留池容量耗尽错误（公开 API 绝不 panic）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelationCapacityError {
    /// 触发的驻留上限。
    pub limit: usize,
}

impl fmt::Display for RelationCapacityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "relation compound selector interner reached its capacity limit ({})",
            self.limit
        )
    }
}

impl std::error::Error for RelationCapacityError {}

#[derive(Clone, Debug)]
enum BitStorage {
    Inline([u64; INLINE_WORDS]),
    Heap(Box<[u64]>),
}

/// 256 位起内联、超限溢出到堆的关系事实位集。
///
/// 规范不变式：`BitStorage::Heap` 仅在至少存在一个下标 `>= 256` 的置位比特时使用，
/// 且末字恒非零；否则一律回落至零堆分配的 `Inline([u64; 4])`。
#[derive(Clone, Debug)]
pub struct RelationBitset {
    storage: BitStorage,
}

impl Default for RelationBitset {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl PartialEq for RelationBitset {
    fn eq(&self, other: &Self) -> bool {
        self.words() == other.words()
    }
}

impl Eq for RelationBitset {}

impl Hash for RelationBitset {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // 按有效非零前缀哈希，保证任何规范实例哈希一致。
        let words = self.words();
        let trimmed_len = trimmed_word_len(words);
        trimmed_len.hash(state);
        for &w in &words[..trimmed_len] {
            w.hash(state);
        }
    }
}

fn trimmed_word_len(words: &[u64]) -> usize {
    let mut len = words.len();
    while len > 0 && words[len - 1] == 0 {
        len -= 1;
    }
    len
}

impl RelationBitset {
    /// 空位集（零堆分配）。
    pub const EMPTY: Self = Self {
        storage: BitStorage::Inline([0; INLINE_WORDS]),
    };

    #[inline]
    fn words(&self) -> &[u64] {
        match &self.storage {
            BitStorage::Inline(w) => w,
            BitStorage::Heap(w) => w,
        }
    }

    /// 位集是否为空。
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.words().iter().all(|&w| w == 0)
    }

    /// 当前是否处于 256 位内联零堆分配表示。
    #[inline]
    pub const fn is_inline(&self) -> bool {
        matches!(self.storage, BitStorage::Inline(_))
    }

    /// 当前底层存储可容纳的比特位数（内联为 256，溢出后为 `words.len() * 64`）。
    #[inline]
    pub fn bit_capacity(&self) -> usize {
        self.words().len() * 64
    }

    /// 置位比特数。
    #[inline]
    pub fn len(&self) -> usize {
        self.words().iter().map(|w| w.count_ones() as usize).sum()
    }

    /// 检查 `id` 对应位是否置位。
    #[inline]
    pub fn contains(&self, id: CompoundId) -> bool {
        let idx = id.index();
        let word = idx / 64;
        let bit = idx % 64;
        self.words()
            .get(word)
            .is_some_and(|&w| (w & (1u64 << bit)) != 0)
    }

    /// 置位 `id`，若原来未置位则返回 `true`。
    pub fn insert(&mut self, id: CompoundId) -> bool {
        let idx = id.index();
        let word = idx / 64;
        let mask = 1u64 << (idx % 64);
        match &mut self.storage {
            BitStorage::Inline(words) if word < INLINE_WORDS => {
                let was_set = (words[word] & mask) != 0;
                words[word] |= mask;
                !was_set
            }
            BitStorage::Inline(words) => {
                let mut vec = vec![0u64; word + 1];
                vec[..INLINE_WORDS].copy_from_slice(words);
                vec[word] |= mask;
                self.storage = BitStorage::Heap(vec.into_boxed_slice());
                true
            }
            BitStorage::Heap(words) if word < words.len() => {
                let was_set = (words[word] & mask) != 0;
                words[word] |= mask;
                !was_set
            }
            BitStorage::Heap(words) => {
                let mut vec = Vec::with_capacity(word + 1);
                vec.extend_from_slice(words);
                vec.resize(word + 1, 0);
                vec[word] |= mask;
                self.storage = BitStorage::Heap(vec.into_boxed_slice());
                true
            }
        }
    }

    /// 清除 `id` 对应位，若原来已置位则返回 `true`。
    pub fn remove(&mut self, id: CompoundId) -> bool {
        let idx = id.index();
        let word = idx / 64;
        let mask = 1u64 << (idx % 64);
        let changed = match &mut self.storage {
            BitStorage::Inline(words) => {
                if word >= INLINE_WORDS || (words[word] & mask) == 0 {
                    return false;
                }
                words[word] &= !mask;
                true
            }
            BitStorage::Heap(words) => {
                if word >= words.len() || (words[word] & mask) == 0 {
                    return false;
                }
                words[word] &= !mask;
                true
            }
        };
        self.canonicalize();
        changed
    }

    /// 按位并入 `other`。
    pub fn union_with(&mut self, other: &Self) {
        if other.is_empty() {
            return;
        }
        match (&mut self.storage, &other.storage) {
            (BitStorage::Inline(lhs), BitStorage::Inline(r)) => {
                for (a, &b) in lhs.iter_mut().zip(r.iter()) {
                    *a |= b;
                }
            }
            (BitStorage::Heap(lhs), BitStorage::Inline(r)) => {
                for (a, &b) in lhs.iter_mut().zip(r.iter()) {
                    *a |= b;
                }
            }
            (BitStorage::Inline(lhs), BitStorage::Heap(r)) => {
                let mut vec = r.to_vec();
                for (a, &b) in vec.iter_mut().zip(lhs.iter()) {
                    *a |= b;
                }
                self.storage = BitStorage::Heap(vec.into_boxed_slice());
            }
            (BitStorage::Heap(lhs), BitStorage::Heap(r)) => {
                if lhs.len() >= r.len() {
                    for (a, &b) in lhs.iter_mut().zip(r.iter()) {
                        *a |= b;
                    }
                } else {
                    let mut vec = r.to_vec();
                    for (a, &b) in vec.iter_mut().zip(lhs.iter()) {
                        *a |= b;
                    }
                    self.storage = BitStorage::Heap(vec.into_boxed_slice());
                }
            }
        }
    }

    /// 判断两个位集是否存在交集。
    #[inline]
    pub fn intersects(&self, other: &Self) -> bool {
        self.words()
            .iter()
            .zip(other.words().iter())
            .any(|(&a, &b)| (a & b) != 0)
    }

    /// 返回按位异或（仅包含发生翻转的位）。
    pub fn xor(&self, other: &Self) -> Self {
        let a = self.words();
        let b = other.words();
        let max_len = a.len().max(b.len());
        if max_len <= INLINE_WORDS {
            let mut out = [0u64; INLINE_WORDS];
            for (i, slot) in out.iter_mut().enumerate() {
                let aw = a.get(i).copied().unwrap_or(0);
                let bw = b.get(i).copied().unwrap_or(0);
                *slot = aw ^ bw;
            }
            return Self {
                storage: BitStorage::Inline(out),
            };
        }
        let mut out = vec![0u64; max_len];
        for (i, slot) in out.iter_mut().enumerate() {
            let aw = a.get(i).copied().unwrap_or(0);
            let bw = b.get(i).copied().unwrap_or(0);
            *slot = aw ^ bw;
        }
        let mut res = Self {
            storage: BitStorage::Heap(out.into_boxed_slice()),
        };
        res.canonicalize();
        res
    }

    /// 返回按位与。
    pub fn bitand(&self, other: &Self) -> Self {
        let a = self.words();
        let b = other.words();
        let min_len = a.len().min(b.len());
        if min_len <= INLINE_WORDS {
            let mut out = [0u64; INLINE_WORDS];
            for i in 0..min_len {
                out[i] = a[i] & b[i];
            }
            return Self {
                storage: BitStorage::Inline(out),
            };
        }
        let mut out = vec![0u64; min_len];
        for i in 0..min_len {
            out[i] = a[i] & b[i];
        }
        let mut res = Self {
            storage: BitStorage::Heap(out.into_boxed_slice()),
        };
        res.canonicalize();
        res
    }

    /// 升序迭代所有置位的 [`CompoundId`]。
    pub fn iter_ones(&self) -> RelationBitIter<'_> {
        let words = self.words();
        let first_word = words.first().copied().unwrap_or(0);
        RelationBitIter {
            words,
            word_idx: 0,
            current: first_word,
        }
    }

    fn canonicalize(&mut self) {
        let BitStorage::Heap(ref words) = self.storage else {
            return;
        };
        let len = trimmed_word_len(words);
        if len <= INLINE_WORDS {
            let mut inline = [0u64; INLINE_WORDS];
            inline[..len].copy_from_slice(&words[..len]);
            self.storage = BitStorage::Inline(inline);
        } else if len < words.len() {
            self.storage = BitStorage::Heap(words[..len].to_vec().into_boxed_slice());
        }
    }
}

/// [`RelationBitset`] 的确定性升序位迭代器。
pub struct RelationBitIter<'a> {
    words: &'a [u64],
    word_idx: usize,
    current: u64,
}

impl Iterator for RelationBitIter<'_> {
    type Item = CompoundId;

    fn next(&mut self) -> Option<Self::Item> {
        while self.current == 0 {
            self.word_idx += 1;
            if self.word_idx >= self.words.len() {
                return None;
            }
            self.current = self.words[self.word_idx];
        }
        let tz = self.current.trailing_zeros() as usize;
        self.current &= self.current - 1;
        CompoundId::from_index(self.word_idx * 64 + tz)
    }
}

/// 判定复合选择器是否为纯局部（求值只依赖节点自身 [`NodeFacts`](super::facts::NodeFacts)
/// 与环境，不依赖父子/兄弟/后代拓扑，且不带伪元素）。
///
/// 使用显式迭代栈防止恶意深层 `:is()`/`:where()`/`:not()` 嵌套触发栈溢出。
pub(crate) fn is_purely_local_compound(root: &CompoundSelector) -> bool {
    let mut stack: Vec<&CompoundSelector> = vec![root];
    while let Some(comp) = stack.pop() {
        if comp.pseudo_element.is_some() {
            return false;
        }
        for simple in &comp.simples {
            match simple {
                SimpleSelector::Class(_) | SimpleSelector::Id(_) | SimpleSelector::Attribute(_) => {
                }
                SimpleSelector::Nesting => return false,
                SimpleSelector::PseudoClass(pc) => match pc {
                    PseudoClass::Hover
                    | PseudoClass::Focus
                    | PseudoClass::FocusVisible
                    | PseudoClass::FocusWithin
                    | PseudoClass::Active
                    | PseudoClass::Disabled
                    | PseudoClass::Enabled
                    | PseudoClass::Checked
                    | PseudoClass::Indeterminate
                    | PseudoClass::PlaceholderShown
                    | PseudoClass::Autofill
                    | PseudoClass::Optional
                    | PseudoClass::Required
                    | PseudoClass::Valid
                    | PseudoClass::Invalid
                    | PseudoClass::UserValid
                    | PseudoClass::UserInvalid
                    | PseudoClass::InRange
                    | PseudoClass::OutOfRange
                    | PseudoClass::Target
                    | PseudoClass::AnyLink
                    | PseudoClass::Link
                    | PseudoClass::Visited
                    | PseudoClass::Inert
                    | PseudoClass::Open
                    | PseudoClass::PopoverOpen
                    | PseudoClass::Defined
                    | PseudoClass::Modal
                    | PseudoClass::Fullscreen
                    | PseudoClass::Vendor(_)
                    | PseudoClass::Default
                    | PseudoClass::Host => {}
                    PseudoClass::HostSelector(inner) => stack.push(inner),
                    PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) => {
                        for complex in list {
                            if !complex.tail.is_empty() {
                                return false;
                            }
                            stack.push(&complex.head);
                        }
                    }
                    // 依赖树拓扑/继承链/档案差异的伪类走结构匹配器与依赖边，不进入纯局部关系位集。
                    PseudoClass::ReadOnly
                    | PseudoClass::ReadWrite
                    | PseudoClass::Empty
                    | PseudoClass::Scope
                    | PseudoClass::Root
                    | PseudoClass::FirstChild
                    | PseudoClass::LastChild
                    | PseudoClass::OnlyChild
                    | PseudoClass::FirstOfType
                    | PseudoClass::LastOfType
                    | PseudoClass::OnlyOfType
                    | PseudoClass::NthChild(_)
                    | PseudoClass::NthChildOf(_, _)
                    | PseudoClass::NthLastChild(_)
                    | PseudoClass::NthLastChildOf(_, _)
                    | PseudoClass::NthOfType(_)
                    | PseudoClass::NthLastOfType(_)
                    | PseudoClass::Dir(_)
                    | PseudoClass::Lang(_)
                    | PseudoClass::Has(_)
                    | PseudoClass::HostContext(_) => return false,
                },
            }
        }
    }
    true
}

/// 将纯局部复合选择器规范化为确定性等价形态，使 `.group:hover`、`:hover.group`
/// 与 `:where(.group):hover` 驻留到同一个 [`CompoundId`]。
pub(crate) fn canonicalize_local_compound(comp: &CompoundSelector) -> CompoundSelector {
    let mut element = comp.element.as_ref().map(canonicalize_element);
    if matches!(
        element,
        Some(ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal)
    ) {
        element = None;
    }

    let mut simples: Vec<SimpleSelector> = Vec::with_capacity(comp.simples.len());
    for simple in &comp.simples {
        flatten_local_simple(simple, &mut element, &mut simples);
    }

    // 显式全序键排序去重，确保规范形态完全不依赖源文本顺序或哈希种子。
    let mut keyed: Vec<(String, SimpleSelector)> = simples
        .into_iter()
        .map(|s| (canonical_simple_key(&s), s))
        .collect();
    keyed.sort_by(|(a, _), (b, _)| a.cmp(b));
    keyed.dedup_by(|(a, _), (b, _)| a == b);

    CompoundSelector {
        element,
        simples: keyed.into_iter().map(|(_, s)| s).collect(),
        pseudo_element: None,
    }
}

fn canonicalize_element(el: &ElementSelector) -> ElementSelector {
    match el {
        ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal => {
            ElementSelector::Universal
        }
        ElementSelector::Tag(t) | ElementSelector::AnyNamespaceTag(t) => {
            ElementSelector::Tag(t.to_ascii_lowercase())
        }
        ElementSelector::NoNamespaceUniversal => ElementSelector::NoNamespaceUniversal,
        ElementSelector::NoNamespaceTag(t) => {
            ElementSelector::NoNamespaceTag(t.to_ascii_lowercase())
        }
    }
}

fn flatten_local_simple(
    simple: &SimpleSelector,
    outer_element: &mut Option<ElementSelector>,
    out: &mut Vec<SimpleSelector>,
) {
    match simple {
        SimpleSelector::Attribute(attr) => {
            out.push(SimpleSelector::Attribute(canonicalize_attr(attr)));
        }
        SimpleSelector::PseudoClass(PseudoClass::Is(list) | PseudoClass::Where(list))
            if list.len() == 1 && list[0].tail.is_empty() =>
        {
            let mut inner = canonicalize_local_compound(&list[0].head);
            let inner_element = std::mem::take(&mut inner.element);
            let inner_simples = std::mem::take(&mut inner.simples);
            match (&outer_element, inner_element) {
                (None, inner_el) => {
                    *outer_element = inner_el;
                    out.extend(inner_simples);
                }
                (Some(_), None) => {
                    out.extend(inner_simples);
                }
                (Some(outer_el), Some(inner_el)) if outer_el == &inner_el => {
                    out.extend(inner_simples);
                }
                (Some(_), Some(inner_el)) => {
                    out.push(SimpleSelector::PseudoClass(PseudoClass::Where(vec![
                        ComplexSelector {
                            head: CompoundSelector {
                                element: Some(inner_el),
                                simples: inner_simples,
                                pseudo_element: None,
                            },
                            tail: Vec::new(),
                        },
                    ])));
                }
            }
        }
        SimpleSelector::PseudoClass(PseudoClass::Is(list) | PseudoClass::Where(list)) => {
            let mut branches = canonicalize_local_complex_list(list);
            if branches.len() == 1 && branches[0].tail.is_empty() {
                let single = branches.pop().expect("single branch");
                flatten_local_simple(
                    &SimpleSelector::PseudoClass(PseudoClass::Where(vec![single])),
                    outer_element,
                    out,
                );
            } else {
                out.push(SimpleSelector::PseudoClass(PseudoClass::Where(branches)));
            }
        }
        SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
            let branches = canonicalize_local_complex_list(list);
            out.push(SimpleSelector::PseudoClass(PseudoClass::Not(branches)));
        }
        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
            out.push(SimpleSelector::PseudoClass(PseudoClass::HostSelector(
                Box::new(canonicalize_local_compound(inner)),
            )));
        }
        other => out.push(other.clone()),
    }
}

fn canonicalize_local_complex_list(list: &[ComplexSelector]) -> Vec<ComplexSelector> {
    let mut keyed: Vec<(String, ComplexSelector)> = list
        .iter()
        .map(|c| {
            let head = canonicalize_local_compound(&c.head);
            let key = canonical_compound_key(&head);
            (
                key,
                ComplexSelector {
                    head,
                    tail: Vec::new(),
                },
            )
        })
        .collect();
    keyed.sort_by(|(a, _), (b, _)| a.cmp(b));
    keyed.dedup_by(|(a, _), (b, _)| a == b);
    keyed.into_iter().map(|(_, c)| c).collect()
}

fn canonicalize_attr(attr: &AttributeSelector) -> AttributeSelector {
    AttributeSelector {
        namespace: attr.namespace,
        name: attr.name.to_ascii_lowercase(),
        matcher: attr.matcher.clone(),
        case_sensitivity: attr.case_sensitivity,
    }
}

fn canonical_compound_key(comp: &CompoundSelector) -> String {
    let mut out = String::new();
    match &comp.element {
        None => out.push('*'),
        Some(ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal) => out.push('*'),
        Some(ElementSelector::Tag(t) | ElementSelector::AnyNamespaceTag(t)) => {
            out.push_str("T:");
            out.push_str(t);
        }
        Some(ElementSelector::NoNamespaceUniversal) => out.push_str("|*"),
        Some(ElementSelector::NoNamespaceTag(t)) => {
            out.push_str("|T:");
            out.push_str(t);
        }
    }
    for simple in &comp.simples {
        out.push('\x1f');
        out.push_str(&canonical_simple_key(simple));
    }
    out
}

fn canonical_simple_key(simple: &SimpleSelector) -> String {
    match simple {
        SimpleSelector::Nesting => String::from("&"),
        SimpleSelector::Class(c) => format!(".{c}"),
        SimpleSelector::Id(id) => format!("#{id}"),
        SimpleSelector::Attribute(attr) => {
            let ns = match attr.namespace {
                AttrNamespace::Default => "",
                AttrNamespace::Any => "*|",
                AttrNamespace::None => "|",
            };
            let cs = match attr.case_sensitivity {
                AttrCaseSensitivity::Default => "",
                AttrCaseSensitivity::Insensitive => " i",
                AttrCaseSensitivity::Sensitive => " s",
            };
            match &attr.matcher {
                None => format!("[{ns}{}]", attr.name),
                Some(AttrMatcher::Exact(v)) => format!("[{ns}{}={v:?}{cs}]", attr.name),
                Some(AttrMatcher::Includes(v)) => format!("[{ns}{}~={v:?}{cs}]", attr.name),
                Some(AttrMatcher::Prefix(v)) => format!("[{ns}{}^={v:?}{cs}]", attr.name),
                Some(AttrMatcher::Suffix(v)) => format!("[{ns}{}$={v:?}{cs}]", attr.name),
                Some(AttrMatcher::Substring(v)) => format!("[{ns}{}*={v:?}{cs}]", attr.name),
                Some(AttrMatcher::DashMatch(v)) => format!("[{ns}{}|={v:?}{cs}]", attr.name),
            }
        }
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Where(list) | PseudoClass::Is(list) => {
                let parts: Vec<String> = list
                    .iter()
                    .map(|c| canonical_compound_key(&c.head))
                    .collect();
                format!(":where({})", parts.join(","))
            }
            PseudoClass::Not(list) => {
                let parts: Vec<String> = list
                    .iter()
                    .map(|c| canonical_compound_key(&c.head))
                    .collect();
                format!(":not({})", parts.join(","))
            }
            PseudoClass::HostSelector(inner) => {
                format!(":host({})", canonical_compound_key(inner))
            }
            other => format!(":{other:?}"),
        },
    }
}

/// 收集纯局部复合选择器会读取的全部 [`PseudoStateFlags`]，用于交互状态翻转时按位过滤待重算位。
pub(crate) fn compound_local_state_deps(root: &CompoundSelector) -> PseudoStateFlags {
    let mut flags = PseudoStateFlags::EMPTY;
    let mut stack: Vec<&CompoundSelector> = vec![root];
    while let Some(comp) = stack.pop() {
        for simple in &comp.simples {
            let SimpleSelector::PseudoClass(pc) = simple else {
                continue;
            };
            match pc {
                PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list) => {
                    for c in list {
                        stack.push(&c.head);
                    }
                }
                PseudoClass::HostSelector(inner) => {
                    flags = flags.union(PseudoStateFlags::HOST);
                    stack.push(inner);
                }
                PseudoClass::AnyLink | PseudoClass::Link => {
                    flags = flags
                        .union(PseudoStateFlags::LINK)
                        .union(PseudoStateFlags::VISITED);
                }
                PseudoClass::Defined => {
                    flags = flags.union(PseudoStateFlags::DEFINED);
                }
                other => {
                    if let Some(flag) = super::matcher::pseudo_state_flag(other) {
                        flags = flags.union(flag);
                    }
                }
            }
        }
    }
    flags
}

/// 驻留池中的单条规范复合选择器记录（跨线程只读共享）。
#[derive(Clone, Debug)]
pub(crate) struct InternedCompoundEntry {
    pub(crate) selector: Arc<CompoundSelector>,
    pub(crate) state_deps: PseudoStateFlags,
}

/// 可独立实例化的有界复合选择器驻留池（支持并行单测在隔离池上验证溢出与原子性）。
#[derive(Debug)]
pub(crate) struct CompoundPool {
    by_selector: HashMap<CompoundSelector, CompoundId>,
    entries: Vec<InternedCompoundEntry>,
    limit: usize,
}

impl CompoundPool {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            by_selector: HashMap::new(),
            entries: Vec::new(),
            limit: limit.min(MAX_INTERNED_RELATION_COMPOUNDS),
        }
    }

    pub(crate) fn check_batch(
        &self,
        compounds: &[CompoundSelector],
    ) -> Result<(), RelationCapacityError> {
        let mut new_unique: HashSet<&CompoundSelector> = HashSet::new();
        for comp in compounds {
            if !self.by_selector.contains_key(comp) {
                new_unique.insert(comp);
            }
        }
        if self
            .entries
            .len()
            .checked_add(new_unique.len())
            .is_none_or(|total| total > self.limit)
        {
            return Err(RelationCapacityError { limit: self.limit });
        }
        Ok(())
    }

    pub(crate) fn intern_infallible(&mut self, comp: CompoundSelector) -> CompoundId {
        if let Some(&id) = self.by_selector.get(&comp) {
            return id;
        }
        let idx = self.entries.len();
        let id = CompoundId::from_index(idx)
            .expect("compound pool capacity was pre-checked before infallible intern");
        let state_deps = compound_local_state_deps(&comp);
        let entry = InternedCompoundEntry {
            selector: Arc::new(comp.clone()),
            state_deps,
        };
        self.entries.push(entry);
        self.by_selector.insert(comp, id);
        id
    }

    #[cfg(test)]
    pub(crate) fn try_intern_batch(
        &mut self,
        compounds: &[CompoundSelector],
    ) -> Result<Vec<CompoundId>, RelationCapacityError> {
        self.check_batch(compounds)?;
        Ok(compounds
            .iter()
            .cloned()
            .map(|c| self.intern_infallible(c))
            .collect())
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

static RELATION_POOL: OnceLock<Mutex<CompoundPool>> = OnceLock::new();

fn lock_relation_pool() -> MutexGuard<'static, CompoundPool> {
    RELATION_POOL
        .get_or_init(|| Mutex::new(CompoundPool::new(MAX_INTERNED_RELATION_COMPOUNDS)))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 供两阶段原子批提交使用的关系驻留池锁守卫。
///
/// 固定锁序恒为 `PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`：所有容量校验在写入前完成，
/// 任一池超限时直接释放全部锁且零写入。
pub(crate) struct RelationPoolBatchGuard {
    guard: MutexGuard<'static, CompoundPool>,
}

impl RelationPoolBatchGuard {
    pub(crate) fn lock() -> Self {
        Self {
            guard: lock_relation_pool(),
        }
    }

    pub(crate) fn check_batch(
        &self,
        compounds: &[CompoundSelector],
    ) -> Result<(), RelationCapacityError> {
        self.guard.check_batch(compounds)
    }

    pub(crate) fn intern_infallible(&mut self, comp: CompoundSelector) -> CompoundId {
        self.guard.intern_infallible(comp)
    }
}

/// 一次性为树内激活的 [`CompoundId`] 集合快照只读选择器表，使帧路径悬停更新完全无锁。
pub(crate) fn snapshot_active_compounds(
    active: &RelationBitset,
) -> Vec<(CompoundId, InternedCompoundEntry)> {
    if active.is_empty() {
        return Vec::new();
    }
    let pool = lock_relation_pool();
    active
        .iter_ones()
        .filter_map(|id| {
            pool.entries
                .get(id.index())
                .cloned()
                .map(|entry| (id, entry))
        })
        .collect()
}

/// 只读探测：检查规范复合选择器是否已驻留在全局关系池中（不写入，供并行安全单测断言零泄漏）。
#[cfg(test)]
pub(crate) fn lookup_existing_compound(comp: &CompoundSelector) -> Option<CompoundId> {
    let canonical = canonicalize_local_compound(comp);
    let pool = lock_relation_pool();
    pool.by_selector.get(&canonical).copied()
}
