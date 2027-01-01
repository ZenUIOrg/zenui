//! 零 `unsafe` 的固定容量内联向量：元素数不超过 `N` 时完全留在栈上，
//! 超出 `N` 后无缝迁移到堆上 [`Vec<T>`]。
//!
//! 面向高频但小基数集合（如作用域节点、样式层、绑定引用与部件层）：
//! 既保持 `#![forbid(unsafe_code)]`，又避免默认热路径的每元素堆分配。

use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Index, IndexMut};

/// 最多内联 `N` 个元素的安全小向量；超过 `N` 时退回堆分配 [`Vec<T>`]。
///
/// 不要求 `T: Copy` 或 `T: Default`；内联槽使用 `[Option<T>; N]`，
/// 配合 `NonZero*` 等 niche 类型时无额外判别式字节开销。
pub struct InlineVec<T, const N: usize> {
    inner: Inner<T, N>,
}

enum Inner<T, const N: usize> {
    Inline { len: usize, slots: [Option<T>; N] },
    Heap(Vec<T>),
}

impl<T, const N: usize> InlineVec<T, N> {
    /// 构造空的内联向量，不触发任何堆分配。
    pub const fn new() -> Self {
        Self {
            inner: Inner::Inline {
                len: 0,
                slots: [const { None }; N],
            },
        }
    }

    /// 构造带预设容量的向量；`capacity <= N` 时保持纯内联存储。
    pub fn with_capacity(capacity: usize) -> Self {
        if capacity <= N {
            Self::new()
        } else {
            Self {
                inner: Inner::Heap(Vec::with_capacity(capacity)),
            }
        }
    }

    /// 当前元素数量。
    #[inline]
    pub fn len(&self) -> usize {
        match &self.inner {
            Inner::Inline { len, .. } => *len,
            Inner::Heap(vec) => vec.len(),
        }
    }

    /// 是否不包含任何元素。
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 当前是否仍在内联存储中（尚未溢出到堆）。
    #[inline]
    pub fn is_inline(&self) -> bool {
        matches!(self.inner, Inner::Inline { .. })
    }

    /// 末尾追加一个元素；超出内联容量 `N` 时自动迁移至堆 `Vec`。
    #[inline]
    pub fn push(&mut self, value: T) {
        match &mut self.inner {
            Inner::Inline { len, slots } if *len < N => {
                slots[*len] = Some(value);
                *len += 1;
            }
            Inner::Inline { len, slots } => {
                let mut vec = Vec::with_capacity(N.saturating_mul(2).max(4));
                for slot in &mut slots[..*len] {
                    if let Some(item) = slot.take() {
                        vec.push(item);
                    }
                }
                vec.push(value);
                self.inner = Inner::Heap(vec);
            }
            Inner::Heap(vec) => vec.push(value),
        }
    }

    /// 弹出并返回末尾元素；为空时返回 `None`。
    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        match &mut self.inner {
            Inner::Inline { len, slots } => {
                if *len == 0 {
                    return None;
                }
                *len -= 1;
                slots[*len].take()
            }
            Inner::Heap(vec) => vec.pop(),
        }
    }

    /// 按下标只读借用元素；越界返回 `None`。
    #[inline]
    pub fn get(&self, index: usize) -> Option<&T> {
        match &self.inner {
            Inner::Inline { len, slots } => {
                if index < *len {
                    slots[index].as_ref()
                } else {
                    None
                }
            }
            Inner::Heap(vec) => vec.get(index),
        }
    }

    /// 按下标可变借用元素；越界返回 `None`。
    #[inline]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        match &mut self.inner {
            Inner::Inline { len, slots } => {
                if index < *len {
                    slots[index].as_mut()
                } else {
                    None
                }
            }
            Inner::Heap(vec) => vec.get_mut(index),
        }
    }

    /// 读取首个元素；为空时返回 `None`。
    #[inline]
    pub fn first(&self) -> Option<&T> {
        self.get(0)
    }

    /// 读取末尾元素；为空时返回 `None`。
    #[inline]
    pub fn last(&self) -> Option<&T> {
        self.len().checked_sub(1).and_then(|idx| self.get(idx))
    }

    /// 清空全部元素；已溢出到堆的实例保留堆容量以避免重复分配。
    pub fn clear(&mut self) {
        match &mut self.inner {
            Inner::Inline { len, slots } => {
                for slot in &mut slots[..*len] {
                    *slot = None;
                }
                *len = 0;
            }
            Inner::Heap(vec) => vec.clear(),
        }
    }

    /// 截断到至多 `new_len` 个元素；若当前长度不大于 `new_len` 则不作修改。
    pub fn truncate(&mut self, new_len: usize) {
        match &mut self.inner {
            Inner::Inline { len, slots } => {
                if new_len < *len {
                    for slot in &mut slots[new_len..*len] {
                        *slot = None;
                    }
                    *len = new_len;
                }
            }
            Inner::Heap(vec) => vec.truncate(new_len),
        }
    }

    /// 按顺序保留满足谓词 `keep` 的元素。
    pub fn retain<F: FnMut(&T) -> bool>(&mut self, mut keep: F) {
        match &mut self.inner {
            Inner::Inline { len, slots } => {
                let mut write = 0usize;
                for read in 0..*len {
                    let keep_item = slots[read].as_ref().is_some_and(&mut keep);
                    if keep_item {
                        if write != read {
                            slots[write] = slots[read].take();
                        }
                        write += 1;
                    } else {
                        slots[read] = None;
                    }
                }
                *len = write;
            }
            Inner::Heap(vec) => vec.retain(keep),
        }
    }

    /// 按顺序遍历元素的只读引用。
    #[inline]
    pub fn iter(&self) -> Iter<'_, T> {
        Iter(match &self.inner {
            Inner::Inline { len, slots } => IterInner::Inline(slots[..*len].iter()),
            Inner::Heap(vec) => IterInner::Heap(vec.iter()),
        })
    }

    /// 按顺序遍历元素的可变引用。
    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_, T> {
        IterMut(match &mut self.inner {
            Inner::Inline { len, slots } => IterMutInner::Inline(slots[..*len].iter_mut()),
            Inner::Heap(vec) => IterMutInner::Heap(vec.iter_mut()),
        })
    }

    /// 转换为标准 [`Vec<T>`]；若已位于堆上则零拷贝移交所有权。
    pub fn into_vec(self) -> Vec<T> {
        match self.inner {
            Inner::Inline { len, mut slots } => {
                let mut vec = Vec::with_capacity(len);
                for slot in &mut slots[..len] {
                    if let Some(item) = slot.take() {
                        vec.push(item);
                    }
                }
                vec
            }
            Inner::Heap(vec) => vec,
        }
    }
}

impl<T, const N: usize> Default for InlineVec<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone, const N: usize> Clone for InlineVec<T, N> {
    fn clone(&self) -> Self {
        match &self.inner {
            Inner::Inline { len, slots } => {
                let mut out = [const { None }; N];
                for (dst, src) in out[..*len].iter_mut().zip(&slots[..*len]) {
                    *dst = src.clone();
                }
                Self {
                    inner: Inner::Inline {
                        len: *len,
                        slots: out,
                    },
                }
            }
            Inner::Heap(vec) => Self {
                inner: Inner::Heap(vec.clone()),
            },
        }
    }
}

impl<T: PartialEq, const N: usize> PartialEq for InlineVec<T, N> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().zip(other.iter()).all(|(a, b)| a == b)
    }
}

impl<T: Eq, const N: usize> Eq for InlineVec<T, N> {}

impl<T: Hash, const N: usize> Hash for InlineVec<T, N> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.len().hash(state);
        for item in self.iter() {
            item.hash(state);
        }
    }
}

impl<T: fmt::Debug, const N: usize> fmt::Debug for InlineVec<T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T, const N: usize> Index<usize> for InlineVec<T, N> {
    type Output = T;

    fn index(&self, index: usize) -> &Self::Output {
        self.get(index)
            .unwrap_or_else(|| panic!("InlineVec index {index} out of bounds (len {})", self.len()))
    }
}

impl<T, const N: usize> IndexMut<usize> for InlineVec<T, N> {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        let len = self.len();
        self.get_mut(index)
            .unwrap_or_else(|| panic!("InlineVec index {index} out of bounds (len {len})"))
    }
}

impl<T, const N: usize> From<Vec<T>> for InlineVec<T, N> {
    fn from(mut vec: Vec<T>) -> Self {
        if vec.len() <= N {
            let mut out = Self::new();
            for item in vec.drain(..) {
                out.push(item);
            }
            out
        } else {
            Self {
                inner: Inner::Heap(vec),
            }
        }
    }
}

impl<T, const N: usize> FromIterator<T> for InlineVec<T, N> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        let mut out = Self::with_capacity(lower);
        for item in iter {
            out.push(item);
        }
        out
    }
}

impl<T, const N: usize> Extend<T> for InlineVec<T, N> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.push(item);
        }
    }
}

/// [`InlineVec`] 的只读迭代器。
pub struct Iter<'a, T>(IterInner<'a, T>);

enum IterInner<'a, T> {
    Inline(std::slice::Iter<'a, Option<T>>),
    Heap(std::slice::Iter<'a, T>),
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterInner::Inline(iter) => iter.next().and_then(Option::as_ref),
            IterInner::Heap(iter) => iter.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            IterInner::Inline(iter) => iter.size_hint(),
            IterInner::Heap(iter) => iter.size_hint(),
        }
    }
}

impl<T> DoubleEndedIterator for Iter<'_, T> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterInner::Inline(iter) => iter.next_back().and_then(Option::as_ref),
            IterInner::Heap(iter) => iter.next_back(),
        }
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {}

/// [`InlineVec`] 的可变迭代器。
pub struct IterMut<'a, T>(IterMutInner<'a, T>);

enum IterMutInner<'a, T> {
    Inline(std::slice::IterMut<'a, Option<T>>),
    Heap(std::slice::IterMut<'a, T>),
}

impl<'a, T> Iterator for IterMut<'a, T> {
    type Item = &'a mut T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterMutInner::Inline(iter) => iter.next().and_then(Option::as_mut),
            IterMutInner::Heap(iter) => iter.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            IterMutInner::Inline(iter) => iter.size_hint(),
            IterMutInner::Heap(iter) => iter.size_hint(),
        }
    }
}

impl<T> DoubleEndedIterator for IterMut<'_, T> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterMutInner::Inline(iter) => iter.next_back().and_then(Option::as_mut),
            IterMutInner::Heap(iter) => iter.next_back(),
        }
    }
}

impl<T> ExactSizeIterator for IterMut<'_, T> {}

/// [`InlineVec`] 的所有权消费迭代器。
pub struct IntoIter<T, const N: usize>(IntoIterInner<T, N>);

enum IntoIterInner<T, const N: usize> {
    Inline {
        front: usize,
        back: usize,
        slots: [Option<T>; N],
    },
    Heap(std::vec::IntoIter<T>),
}

impl<T, const N: usize> Iterator for IntoIter<T, N> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IntoIterInner::Inline { front, back, slots } => {
                if *front >= *back {
                    return None;
                }
                let item = slots[*front].take();
                *front += 1;
                item
            }
            IntoIterInner::Heap(iter) => iter.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            IntoIterInner::Inline { front, back, .. } => {
                let rem = back.saturating_sub(*front);
                (rem, Some(rem))
            }
            IntoIterInner::Heap(iter) => iter.size_hint(),
        }
    }
}

impl<T, const N: usize> DoubleEndedIterator for IntoIter<T, N> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IntoIterInner::Inline { front, back, slots } => {
                if *front >= *back {
                    return None;
                }
                *back -= 1;
                slots[*back].take()
            }
            IntoIterInner::Heap(iter) => iter.next_back(),
        }
    }
}

impl<T, const N: usize> ExactSizeIterator for IntoIter<T, N> {}

impl<T, const N: usize> IntoIterator for InlineVec<T, N> {
    type Item = T;
    type IntoIter = IntoIter<T, N>;

    fn into_iter(self) -> Self::IntoIter {
        IntoIter(match self.inner {
            Inner::Inline { len, slots } => IntoIterInner::Inline {
                front: 0,
                back: len,
                slots,
            },
            Inner::Heap(vec) => IntoIterInner::Heap(vec.into_iter()),
        })
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a InlineVec<T, N> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a mut InlineVec<T, N> {
    type Item = &'a mut T;
    type IntoIter = IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[derive(Debug)]
    struct DropCounter {
        id: usize,
        drops: Arc<AtomicUsize>,
    }

    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn stays_inline_up_to_n_and_spills_seamlessly_to_heap() {
        let mut v: InlineVec<u32, 2> = InlineVec::new();
        assert!(v.is_empty());
        assert!(v.is_inline());

        v.push(10);
        v.push(20);
        assert!(v.is_inline());
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], 10);
        assert_eq!(v[1], 20);
        assert_eq!(v.first(), Some(&10));
        assert_eq!(v.last(), Some(&20));

        v.push(30);
        assert!(!v.is_inline());
        assert_eq!(v.len(), 3);
        assert_eq!(v.iter().copied().collect::<Vec<_>>(), vec![10, 20, 30]);
        assert_eq!(
            v.iter().rev().copied().collect::<Vec<_>>(),
            vec![30, 20, 10]
        );

        assert_eq!(v.pop(), Some(30));
        assert_eq!(v.len(), 2);
    }

    #[test]
    fn equality_and_hash_ignore_inline_vs_heap_representation() {
        let mut inline: InlineVec<u32, 2> = InlineVec::new();
        inline.push(1);
        inline.push(2);

        let mut spilled: InlineVec<u32, 2> = InlineVec::new();
        spilled.push(1);
        spilled.push(2);
        spilled.push(3);
        spilled.pop();

        assert!(inline.is_inline());
        assert!(!spilled.is_inline());
        assert_eq!(inline, spilled);

        let hash_of = |v: &InlineVec<u32, 2>| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            v.hash(&mut h);
            h.finish()
        };
        assert_eq!(hash_of(&inline), hash_of(&spilled));
    }

    #[test]
    fn truncate_retain_clear_and_into_iter_drop_every_item_exactly_once() {
        let drops = Arc::new(AtomicUsize::new(0));
        let mk = |id| DropCounter {
            id,
            drops: Arc::clone(&drops),
        };

        let mut v: InlineVec<DropCounter, 4> = InlineVec::new();
        for i in 0..4 {
            v.push(mk(i));
        }
        v.retain(|item| item.id % 2 == 0);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].id, 0);
        assert_eq!(v[1].id, 2);

        v.truncate(1);
        assert_eq!(drops.load(Ordering::SeqCst), 3);
        assert_eq!(v.len(), 1);

        let mut iter = v.into_iter();
        assert_eq!(iter.next().map(|x| x.id), Some(0));
        assert_eq!(drops.load(Ordering::SeqCst), 4);
        assert!(iter.next().is_none());
    }
}
