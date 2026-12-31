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

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock, PoisonError, RwLock, RwLockWriteGuard};

use super::slab::ChunkedSlab;

use zenui_css_value_parse::selector::{
    AttrCaseSensitivity, AttrMatcher, AttrNamespace, ComplexSelector, CompoundSelector,
    ElementSelector, PseudoClass, SimpleSelector,
};

use super::facts::PseudoStateFlags;

/// 关系复合选择器位集的内联位数（4 × `u64` = 256 位，零堆分配）。
pub const INLINE_RELATION_BITS: usize = 256;

/// 全局关系复合选择器驻留池的硬上限；超出即返回解析期容量错误。
pub const MAX_INTERNED_RELATION_COMPOUNDS: usize = 4_096;

/// 单个可进入关系位集快路径驻留池的局部复合选择器字节上限（超出者回退结构路径，零克隆零池占用）。
pub(crate) const MAX_INTERNED_RELATION_COMPOUND_BYTES: usize = 64 * 1024;

/// 全局关系复合选择器驻留池累计堆字节上限（防止大选择器持续累积常驻内存）。
const MAX_INTERNED_RELATION_POOL_BYTES: usize = 16 << 20;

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
///
/// 非纯局部复合选择器（含伪元素、`:is()`/`:where()`/`:not()` 内组合符链、树拓扑伪类或 `:has()`）
/// 或超过 [`MAX_INTERNED_RELATION_COMPOUND_BYTES`] 的超大复合选择器恒返回 `None`，
/// 回退结构依赖路径，既杜绝非局部降维又防止巨型伪造复合选择器触发预规范化峰值或常驻池放大。
pub(crate) fn try_canonicalize_local_compound(comp: &CompoundSelector) -> Option<CompoundSelector> {
    super::sheet_descendant::compound_ast_bytes_within(comp, MAX_INTERNED_RELATION_COMPOUND_BYTES)?;
    if !is_purely_local_compound(comp) {
        return None;
    }
    Some(canonicalize_local_compound_unchecked(comp))
}

/// 迭代规范化已通过 [`is_purely_local_compound`] 校验的局部复合选择器（零调用栈递归）。
fn canonicalize_local_compound_unchecked(root: &CompoundSelector) -> CompoundSelector {
    enum ChildKind {
        IsOrWhere(usize),
        Not(usize),
        HostSelector,
    }
    enum Step<'a> {
        Visit(&'a CompoundSelector),
        Finish {
            element: Option<ElementSelector>,
            plain: Vec<SimpleSelector>,
            children: Vec<ChildKind>,
        },
    }

    fn merge_single_is_where(
        mut inner: CompoundSelector,
        outer_element: &mut Option<ElementSelector>,
        out: &mut Vec<SimpleSelector>,
    ) {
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

    let mut stack = vec![Step::Visit(root)];
    let mut results: Vec<CompoundSelector> = Vec::new();

    while let Some(step) = stack.pop() {
        match step {
            Step::Visit(comp) => {
                let mut element = comp.element.as_ref().map(canonicalize_element);
                if matches!(
                    element,
                    Some(ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal)
                ) {
                    element = None;
                }
                let mut plain = Vec::with_capacity(comp.simples.len());
                let mut children = Vec::new();
                let mut to_visit: Vec<&CompoundSelector> = Vec::new();
                for simple in &comp.simples {
                    match simple {
                        SimpleSelector::PseudoClass(
                            PseudoClass::Is(list) | PseudoClass::Where(list),
                        ) => {
                            children.push(ChildKind::IsOrWhere(list.len()));
                            for branch in list {
                                debug_assert!(branch.tail.is_empty());
                                to_visit.push(&branch.head);
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::Not(list)) => {
                            children.push(ChildKind::Not(list.len()));
                            for branch in list {
                                debug_assert!(branch.tail.is_empty());
                                to_visit.push(&branch.head);
                            }
                        }
                        SimpleSelector::PseudoClass(PseudoClass::HostSelector(inner)) => {
                            children.push(ChildKind::HostSelector);
                            to_visit.push(inner);
                        }
                        other => plain.push(other.clone()),
                    }
                }
                stack.push(Step::Finish {
                    element,
                    plain,
                    children,
                });
                for child in to_visit.into_iter().rev() {
                    stack.push(Step::Visit(child));
                }
            }
            Step::Finish {
                mut element,
                plain,
                children,
            } => {
                let total_children: usize = children
                    .iter()
                    .map(|k| match *k {
                        ChildKind::IsOrWhere(n) | ChildKind::Not(n) => n,
                        ChildKind::HostSelector => 1,
                    })
                    .sum();
                let start = results.len() - total_children;
                let mut drained = results.drain(start..);
                let mut simples = plain;
                for kind in children {
                    match kind {
                        ChildKind::IsOrWhere(n) => {
                            if n == 1 {
                                let single = drained.next().expect("single child");
                                merge_single_is_where(single, &mut element, &mut simples);
                            } else {
                                let mut items: Vec<CompoundSelector> =
                                    drained.by_ref().take(n).collect();
                                if items.len() > 1 {
                                    items.sort_by(cmp_compound);
                                    items.dedup();
                                }
                                if items.len() == 1 {
                                    let single = items.pop().expect("single dedup branch");
                                    merge_single_is_where(single, &mut element, &mut simples);
                                } else {
                                    let branches = items
                                        .into_iter()
                                        .map(|head| ComplexSelector {
                                            head,
                                            tail: Vec::new(),
                                        })
                                        .collect();
                                    simples.push(SimpleSelector::PseudoClass(PseudoClass::Where(
                                        branches,
                                    )));
                                }
                            }
                        }
                        ChildKind::Not(n) => {
                            let mut items: Vec<CompoundSelector> =
                                drained.by_ref().take(n).collect();
                            if items.len() > 1 {
                                items.sort_by(cmp_compound);
                                items.dedup();
                            }
                            let branches = items
                                .into_iter()
                                .map(|head| ComplexSelector {
                                    head,
                                    tail: Vec::new(),
                                })
                                .collect();
                            simples.push(SimpleSelector::PseudoClass(PseudoClass::Not(branches)));
                        }
                        ChildKind::HostSelector => {
                            let inner = drained.next().expect("host child");
                            simples.push(SimpleSelector::PseudoClass(PseudoClass::HostSelector(
                                Box::new(inner),
                            )));
                        }
                    }
                }
                drop(drained);

                if simples.len() > 1 {
                    simples.sort_by(cmp_simple);
                    simples.dedup();
                }

                results.push(CompoundSelector {
                    element,
                    simples,
                    pseudo_element: None,
                });
            }
        }
    }
    results.pop().expect("root canonical compound")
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

enum CmpPair<'a> {
    Comp(&'a CompoundSelector, &'a CompoundSelector),
    Simple(&'a SimpleSelector, &'a SimpleSelector),
}

fn element_order_key(el: &Option<ElementSelector>) -> (u8, &str) {
    match el {
        None | Some(ElementSelector::Universal | ElementSelector::AnyNamespaceUniversal) => (0, ""),
        Some(ElementSelector::Tag(t) | ElementSelector::AnyNamespaceTag(t)) => (1, t.as_str()),
        Some(ElementSelector::NoNamespaceUniversal) => (2, ""),
        Some(ElementSelector::NoNamespaceTag(t)) => (3, t.as_str()),
    }
}

fn attr_matcher_order_key(m: &Option<AttrMatcher>) -> (u8, &str) {
    match m {
        None => (0, ""),
        Some(AttrMatcher::Exact(v)) => (1, v.as_str()),
        Some(AttrMatcher::Includes(v)) => (2, v.as_str()),
        Some(AttrMatcher::Prefix(v)) => (3, v.as_str()),
        Some(AttrMatcher::Suffix(v)) => (4, v.as_str()),
        Some(AttrMatcher::Substring(v)) => (5, v.as_str()),
        Some(AttrMatcher::DashMatch(v)) => (6, v.as_str()),
    }
}

fn local_pseudo_tag(pc: &PseudoClass) -> u8 {
    match pc {
        PseudoClass::Hover => 1,
        PseudoClass::Focus => 2,
        PseudoClass::FocusVisible => 3,
        PseudoClass::FocusWithin => 4,
        PseudoClass::Active => 5,
        PseudoClass::Disabled => 6,
        PseudoClass::Enabled => 7,
        PseudoClass::Checked => 8,
        PseudoClass::Indeterminate => 9,
        PseudoClass::PlaceholderShown => 10,
        PseudoClass::Autofill => 11,
        PseudoClass::Optional => 12,
        PseudoClass::Required => 13,
        PseudoClass::Valid => 14,
        PseudoClass::Invalid => 15,
        PseudoClass::UserValid => 16,
        PseudoClass::UserInvalid => 17,
        PseudoClass::InRange => 18,
        PseudoClass::OutOfRange => 19,
        PseudoClass::Target => 20,
        PseudoClass::AnyLink => 21,
        PseudoClass::Link => 22,
        PseudoClass::Visited => 23,
        PseudoClass::Inert => 24,
        PseudoClass::Open => 25,
        PseudoClass::PopoverOpen => 26,
        PseudoClass::Defined => 27,
        PseudoClass::Modal => 28,
        PseudoClass::Fullscreen => 29,
        PseudoClass::Default => 30,
        PseudoClass::Host => 31,
        PseudoClass::Vendor(_) => 32,
        PseudoClass::HostSelector(_) => 33,
        PseudoClass::Where(_) | PseudoClass::Is(_) => 34,
        PseudoClass::Not(_) => 35,
        _ => 255,
    }
}

fn simple_kind_tag(s: &SimpleSelector) -> u8 {
    match s {
        SimpleSelector::Nesting => 0,
        SimpleSelector::Class(_) => 1,
        SimpleSelector::Id(_) => 2,
        SimpleSelector::Attribute(_) => 3,
        SimpleSelector::PseudoClass(_) => 4,
    }
}

/// 零堆键分配迭代结构序比较器：直接按 AST 字段字典序比较规范局部复合选择器，
/// 彻底消除 `encode_*_key` 字节键拷贝与深层嵌套的 O(D × N) 子树重序列化。
fn run_cmp_stack(mut stack: Vec<CmpPair<'_>>) -> Ordering {
    while let Some(pair) = stack.pop() {
        match pair {
            CmpPair::Comp(a, b) => {
                let ord = element_order_key(&a.element)
                    .cmp(&element_order_key(&b.element))
                    .then_with(|| a.simples.len().cmp(&b.simples.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
                for (sa, sb) in a.simples.iter().zip(b.simples.iter()).rev() {
                    stack.push(CmpPair::Simple(sa, sb));
                }
            }
            CmpPair::Simple(a, b) => {
                let tag_ord = simple_kind_tag(a).cmp(&simple_kind_tag(b));
                if tag_ord != Ordering::Equal {
                    return tag_ord;
                }
                match (a, b) {
                    (SimpleSelector::Nesting, SimpleSelector::Nesting) => {}
                    (SimpleSelector::Class(ca), SimpleSelector::Class(cb))
                    | (SimpleSelector::Id(ca), SimpleSelector::Id(cb)) => {
                        let ord = ca.cmp(cb);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (SimpleSelector::Attribute(aa), SimpleSelector::Attribute(ab)) => {
                        let ns = |n| match n {
                            AttrNamespace::Default => 0u8,
                            AttrNamespace::Any => 1,
                            AttrNamespace::None => 2,
                        };
                        let cs = |c| match c {
                            AttrCaseSensitivity::Default => 0u8,
                            AttrCaseSensitivity::Insensitive => 1,
                            AttrCaseSensitivity::Sensitive => 2,
                        };
                        let ord = ns(aa.namespace)
                            .cmp(&ns(ab.namespace))
                            .then_with(|| cs(aa.case_sensitivity).cmp(&cs(ab.case_sensitivity)))
                            .then_with(|| aa.name.cmp(&ab.name))
                            .then_with(|| {
                                attr_matcher_order_key(&aa.matcher)
                                    .cmp(&attr_matcher_order_key(&ab.matcher))
                            });
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    (SimpleSelector::PseudoClass(pa), SimpleSelector::PseudoClass(pb)) => {
                        let ord = local_pseudo_tag(pa).cmp(&local_pseudo_tag(pb));
                        if ord != Ordering::Equal {
                            return ord;
                        }
                        match (pa, pb) {
                            (PseudoClass::Vendor(va), PseudoClass::Vendor(vb)) => {
                                let o = va.cmp(vb);
                                if o != Ordering::Equal {
                                    return o;
                                }
                            }
                            (PseudoClass::HostSelector(ia), PseudoClass::HostSelector(ib)) => {
                                stack.push(CmpPair::Comp(ia, ib));
                            }
                            (
                                PseudoClass::Where(la) | PseudoClass::Is(la),
                                PseudoClass::Where(lb) | PseudoClass::Is(lb),
                            )
                            | (PseudoClass::Not(la), PseudoClass::Not(lb)) => {
                                let o = la.len().cmp(&lb.len());
                                if o != Ordering::Equal {
                                    return o;
                                }
                                for (lhs_b, rhs_b) in la.iter().zip(lb.iter()).rev() {
                                    stack.push(CmpPair::Comp(&lhs_b.head, &rhs_b.head));
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
    Ordering::Equal
}

fn cmp_compound(a: &CompoundSelector, b: &CompoundSelector) -> Ordering {
    run_cmp_stack(vec![CmpPair::Comp(a, b)])
}

fn cmp_simple(a: &SimpleSelector, b: &SimpleSelector) -> Ordering {
    run_cmp_stack(vec![CmpPair::Simple(a, b)])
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

/// 可独立实例化的有界复合选择器驻留池（共享单一 `Arc<CompoundSelector>` 且受条目数与累计字节双重上限保护）。
#[derive(Debug)]
pub(crate) struct CompoundPool {
    by_selector: HashMap<Arc<CompoundSelector>, CompoundId>,
    len: usize,
    limit: usize,
    total_bytes: usize,
    max_bytes: usize,
}

impl CompoundPool {
    pub(crate) fn new(limit: usize) -> Self {
        Self::with_limits(limit, MAX_INTERNED_RELATION_POOL_BYTES)
    }

    pub(crate) fn with_limits(limit: usize, max_bytes: usize) -> Self {
        Self {
            by_selector: HashMap::new(),
            len: 0,
            limit: limit.min(MAX_INTERNED_RELATION_COMPOUNDS),
            total_bytes: 0,
            max_bytes,
        }
    }

    pub(crate) fn check_batch(
        &self,
        compounds: &[CompoundSelector],
    ) -> Result<(), RelationCapacityError> {
        let mut new_unique: HashSet<&CompoundSelector> = HashSet::new();
        let mut added_bytes = 0usize;
        for comp in compounds {
            if !self.by_selector.contains_key(comp) && new_unique.insert(comp) {
                let Some(comp_bytes) = super::sheet_descendant::compound_ast_bytes_within(
                    comp,
                    MAX_INTERNED_RELATION_COMPOUND_BYTES,
                ) else {
                    return Err(RelationCapacityError { limit: self.limit });
                };
                added_bytes = added_bytes.saturating_add(comp_bytes);
            }
        }
        if self
            .len
            .checked_add(new_unique.len())
            .is_none_or(|total| total > self.limit)
            || self
                .total_bytes
                .checked_add(added_bytes)
                .is_none_or(|total| total > self.max_bytes)
        {
            return Err(RelationCapacityError { limit: self.limit });
        }
        Ok(())
    }

    pub(crate) fn intern_infallible(
        &mut self,
        comp: CompoundSelector,
    ) -> (CompoundId, Option<InternedCompoundEntry>) {
        if let Some(&id) = self.by_selector.get(&comp) {
            return (id, None);
        }
        let idx = self.len;
        let id = CompoundId::from_index(idx)
            .expect("compound pool capacity was pre-checked before infallible intern");
        let state_deps = compound_local_state_deps(&comp);
        let comp_bytes = super::sheet_descendant::compound_ast_bytes(&comp);
        let shared = Arc::new(comp);
        let entry = InternedCompoundEntry {
            selector: Arc::clone(&shared),
            state_deps,
        };
        self.len += 1;
        self.total_bytes = self.total_bytes.saturating_add(comp_bytes);
        self.by_selector.insert(shared, id);
        (id, Some(entry))
    }

    #[cfg(all(test, feature = "runtime-css"))]
    pub(crate) fn try_intern_batch(
        &mut self,
        compounds: &[CompoundSelector],
    ) -> Result<Vec<CompoundId>, RelationCapacityError> {
        self.check_batch(compounds)?;
        Ok(compounds
            .iter()
            .cloned()
            .map(|c| self.intern_infallible(c).0)
            .collect())
    }

    #[cfg(all(test, feature = "runtime-css"))]
    pub(crate) fn len(&self) -> usize {
        self.len
    }
}

const _: () = assert!(128 * 32 == MAX_INTERNED_RELATION_COMPOUNDS);
static RELATION_SLAB: ChunkedSlab<InternedCompoundEntry, 128, 32> = ChunkedSlab::new();
static RELATION_POOL: OnceLock<RwLock<CompoundPool>> = OnceLock::new();

fn relation_pool_lock() -> &'static RwLock<CompoundPool> {
    RELATION_POOL.get_or_init(|| RwLock::new(CompoundPool::new(MAX_INTERNED_RELATION_COMPOUNDS)))
}

fn lock_relation_pool_write() -> RwLockWriteGuard<'static, CompoundPool> {
    relation_pool_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 供两阶段原子批提交使用的关系驻留池锁守卫。
///
/// 固定锁序恒为 `PROP_INTERNER -> VALUE_POOL -> RELATION_POOL`：所有容量校验在写入前完成，
/// 任一池超限时直接释放全部锁且零写入。
pub(crate) struct RelationPoolBatchGuard {
    guard: RwLockWriteGuard<'static, CompoundPool>,
}

impl RelationPoolBatchGuard {
    pub(crate) fn lock() -> Self {
        Self {
            guard: lock_relation_pool_write(),
        }
    }

    pub(crate) fn check_batch(
        &self,
        compounds: &[CompoundSelector],
    ) -> Result<(), RelationCapacityError> {
        self.guard.check_batch(compounds)
    }

    pub(crate) fn intern_infallible(&mut self, comp: CompoundSelector) -> CompoundId {
        let (id, inserted) = self.guard.intern_infallible(comp);
        if let Some(entry) = inserted {
            RELATION_SLAB.set(id.index(), entry);
        }
        id
    }
}

/// 一次性为树内激活的 [`CompoundId`] 集合快照只读选择器表，读路径完全无锁。
pub(crate) fn snapshot_active_compounds(
    active: &RelationBitset,
) -> Vec<(CompoundId, InternedCompoundEntry)> {
    if active.is_empty() {
        return Vec::new();
    }
    active
        .iter_ones()
        .filter_map(|id| {
            RELATION_SLAB
                .get(id.index())
                .cloned()
                .map(|entry| (id, entry))
        })
        .collect()
}

/// 只读探测：检查规范复合选择器是否已驻留在全局关系池中（不写入，供并行安全单测断言零泄漏）。
#[cfg(all(test, feature = "runtime-css"))]
pub(crate) fn lookup_existing_compound(comp: &CompoundSelector) -> Option<CompoundId> {
    let canonical = try_canonicalize_local_compound(comp)?;
    let pool = relation_pool_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    pool.by_selector.get(&canonical).copied()
}
