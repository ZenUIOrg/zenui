//! 快照元素的不可变持久子节点序列与迭代器。

use std::fmt;
use std::sync::Arc;

use crate::{SnapshotElement, SnapshotNode};

/// 子节点持久序列的块大小。
///
/// 只影响路径复制的复制成本，不是公共契约：替换一个子节点最多复制它所在
/// 的块和块指针路径，不复制未变化的兄弟子树。
const CHILD_CHUNK: usize = 16;

/// 一个节点的共享句柄；块内与节点缓存都保存它。
type NodeHandle = Arc<SnapshotNode>;

/// 一个节点块；除末块外固定 `CHILD_CHUNK` 个句柄。
type NodeChunk = Arc<[NodeHandle]>;

/// 子节点序列的块数组。
///
/// 外层句柄是薄的 `Arc<ChunkList>`（单指针）：`Arc<[T]>` 的胖指针会占
/// 16 B，把元素槽头的 64–104 B 预算挤出；共享仍按块数组的内层 `Arc`
/// 完成，不复制块。
#[derive(Clone)]
pub(crate) struct ChunkList {
    pub(crate) chunks: Box<[NodeChunk]>,
}

impl ChunkList {
    pub(crate) fn as_slice(&self) -> &[NodeChunk] {
        &self.chunks
    }
}

/// 已提交元素的子节点持久序列。
///
/// 块与节点句柄都经 `Arc` 共享：路径复制替换一个子节点时只重建该子节点
/// 所在的块，未变化的块沿用它原来的 `Arc`，连接块指针的外层序列按块数
/// 复制。序列长度由块数推出（除末块外每块定长），不需要额外计数字段。
/// 序列不可变，旧快照根持有的句柄始终有效。
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct SnapshotChildren {
    /// 块数组；空序列不分配。
    pub(crate) chunks: Option<Arc<ChunkList>>,
}

impl SnapshotChildren {
    /// 子节点数。
    pub fn len(&self) -> usize {
        let Some(chunks) = self.chunks.as_deref() else {
            return 0;
        };
        let chunks = chunks.as_slice();
        let last = chunks.last().map_or(0, |chunk| chunk.len());
        chunks.len().saturating_sub(1) * CHILD_CHUNK + last
    }

    /// 是否没有子节点。
    pub fn is_empty(&self) -> bool {
        self.chunks.is_none()
    }

    /// 按下标 O(1) 随机访问单个子节点；越界返回 `None`。
    pub fn get(&self, index: usize) -> Option<&SnapshotNode> {
        let chunks = self.chunks.as_deref()?.as_slice();
        let chunk = chunks.get(index / CHILD_CHUNK)?;
        chunk.get(index % CHILD_CHUNK).map(Arc::as_ref)
    }

    /// 按呈现顺序迭代子节点。
    pub fn iter(&self) -> ChildrenIter<'_> {
        ChildrenIter {
            chunks: self
                .chunks
                .as_deref()
                .map_or([].as_slice(), ChunkList::as_slice)
                .iter(),
            nodes: [].iter(),
        }
    }

    /// 由已有句柄装配序列；与 `previous` 共享未变化的块。
    ///
    /// 整段句柄都未变化时直接共享 `previous` 的整个序列；否则逐块比较，
    /// 相同块沿用旧 `Arc`。块按位置对齐，因此同位置替换只重建一个块，
    /// 插入/删除会让后续块重新分块——结构变化允许比路径复制更大的复制量。
    #[doc(hidden)]
    pub fn rebuild(previous: Option<&Self>, nodes: Vec<NodeHandle>) -> Self {
        if nodes.is_empty() {
            return Self::default();
        }
        if let Some(previous) = previous
            && previous.len() == nodes.len()
            && previous
                .chunks
                .as_deref()
                .is_some_and(|chunks| chunks_are_shared(chunks.as_slice(), &nodes))
        {
            return previous.clone();
        }
        let old_chunks = previous.and_then(|previous| previous.chunks.as_deref());
        let mut chunks: Vec<NodeChunk> = Vec::with_capacity(nodes.len().div_ceil(CHILD_CHUNK));
        for (index, window) in nodes.chunks(CHILD_CHUNK).enumerate() {
            match old_chunks.and_then(|chunks| chunks.as_slice().get(index)) {
                Some(old) if chunk_is_shared(old, window) => {
                    chunks.push(Arc::clone(old));
                }
                _ => chunks.push(Arc::from(window.to_vec())),
            }
        }
        Self {
            chunks: Some(Arc::new(ChunkList {
                chunks: chunks.into_boxed_slice(),
            })),
        }
    }

    /// 由独占节点装配序列；每个节点得到自己的共享句柄。
    #[doc(hidden)]
    pub fn from_nodes(nodes: Vec<SnapshotNode>) -> Self {
        let handles = nodes.into_iter().map(Arc::new).collect();
        Self::rebuild(None, handles)
    }

    /// 两个序列是否共享全部块（含外层数组）。
    pub(crate) fn shares_with(&self, other: &Self) -> bool {
        match (self.chunks.as_deref(), other.chunks.as_deref()) {
            (None, None) => true,
            (Some(left), Some(right)) => {
                let left = left.as_slice();
                let right = right.as_slice();
                Arc::ptr_eq(
                    self.chunks.as_ref().expect("left sequence is present"),
                    other.chunks.as_ref().expect("right sequence is present"),
                ) || (left.len() == right.len()
                    && left
                        .iter()
                        .zip(right.iter())
                        .all(|(left, right)| Arc::ptr_eq(left, right)))
            }
            _ => false,
        }
    }

    /// 等长序列的块级共享剪枝差分：按 16 条块用 `Arc::ptr_eq` 跳过未变化整块与未变化子节点句柄，
    /// 仅对句柄地址不同的配对调用 `f(index, old_node, new_node)`；`f` 返回 `false` 时立即提前终止。
    pub(crate) fn diff_unshared_pairs<'a, 'b>(
        &'a self,
        other: &'b Self,
        mut f: impl FnMut(usize, &'a SnapshotNode, &'b SnapshotNode) -> bool,
    ) -> bool {
        debug_assert_eq!(self.len(), other.len());
        match (self.chunks.as_ref(), other.chunks.as_ref()) {
            (None, None) => true,
            (Some(l_arc), Some(r_arc)) => {
                if Arc::ptr_eq(l_arc, r_arc) {
                    return true;
                }
                let l_chunks = l_arc.as_slice();
                let r_chunks = r_arc.as_slice();
                debug_assert_eq!(l_chunks.len(), r_chunks.len());
                for (chunk_idx, (lc, rc)) in l_chunks.iter().zip(r_chunks.iter()).enumerate() {
                    if Arc::ptr_eq(lc, rc) {
                        continue;
                    }
                    let base = chunk_idx * CHILD_CHUNK;
                    for (slot, (ln, rn)) in lc.iter().zip(rc.iter()).enumerate() {
                        if Arc::ptr_eq(ln, rn) {
                            continue;
                        }
                        if !f(base + slot, ln.as_ref(), rn.as_ref()) {
                            return false;
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }
}

/// 按块顺序遍历子节点；不分配中间集合。
#[doc(hidden)]
pub struct ChildrenIter<'a> {
    chunks: std::slice::Iter<'a, NodeChunk>,
    nodes: std::slice::Iter<'a, NodeHandle>,
}

impl<'a> Iterator for ChildrenIter<'a> {
    type Item = &'a SnapshotNode;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(node) = self.nodes.next() {
                return Some(node);
            }
            self.nodes = self.chunks.next()?.iter();
        }
    }
}

/// 先序遍历快照元素的迭代器；只在元素处下钻。
pub(crate) struct ElementsIter<'a> {
    pub(crate) roots: std::slice::Iter<'a, SnapshotNode>,
    pub(crate) stack: Vec<ChildrenIter<'a>>,
}

impl<'a> Iterator for ElementsIter<'a> {
    type Item = &'a SnapshotElement;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(iter) = self.stack.last_mut() {
                match iter.next() {
                    Some(SnapshotNode::Element(element)) => {
                        self.stack.push(element.children.iter());
                        return Some(element);
                    }
                    Some(SnapshotNode::Text(_)) => {}
                    None => {
                        self.stack.pop();
                    }
                }
                continue;
            }
            match self.roots.next()? {
                SnapshotNode::Element(element) => {
                    self.stack.push(element.children.iter());
                    return Some(element);
                }
                SnapshotNode::Text(_) => {}
            }
        }
    }
}

/// 新序列的每个块都与旧块共享同一批节点句柄。
fn chunks_are_shared(old: &[NodeChunk], nodes: &[NodeHandle]) -> bool {
    old.len() == nodes.len().div_ceil(CHILD_CHUNK)
        && old
            .iter()
            .zip(nodes.chunks(CHILD_CHUNK))
            .all(|(old, window)| chunk_is_shared(old, window))
}

fn chunk_is_shared(old: &[NodeHandle], window: &[NodeHandle]) -> bool {
    old.len() == window.len()
        && old
            .iter()
            .zip(window)
            .all(|(old, node)| Arc::ptr_eq(old, node))
}

impl PartialEq for SnapshotChildren {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Eq for SnapshotChildren {}

impl fmt::Debug for SnapshotChildren {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}
