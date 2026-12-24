//! 零 unsafe、读路径完全无锁（wait-free）的分块追加式驻留槽表。
//!
//! 写入侧由各全局驻留池自身的 `RwLock` 写锁串行分配单调递增下标，先通过
//! [`ChunkedSlab::set`] 写入槽位再将句柄发布到索引表；一旦句柄发布，读路径仅做
//! 两次 `OnceLock::get` 原子读即可返回 `&'static T`，消除全部锁争用、引用计数
//! 抖动与热路径深拷贝。

use std::sync::OnceLock;

/// 固定上限的分块只增不删槽表（容量 `CHUNK * CHUNKS`），满足 `#![forbid(unsafe_code)]`。
pub(crate) struct ChunkedSlab<T: 'static, const CHUNK: usize, const CHUNKS: usize> {
    chunks: [OnceLock<Box<[OnceLock<T>]>>; CHUNKS],
}

impl<T: 'static, const CHUNK: usize, const CHUNKS: usize> ChunkedSlab<T, CHUNK, CHUNKS> {
    /// 编译期零初始化空表；仅在实际写入对应分块时才按需分配堆切片。
    pub(crate) const fn new() -> Self {
        Self {
            chunks: [const { OnceLock::new() }; CHUNKS],
        }
    }

    /// 写入单调递增的新槽位 `index`（调用方必须在写锁下保证每个下标至多初始化一次）。
    #[inline]
    pub(crate) fn set(&self, index: usize, value: T) {
        let chunk_idx = index / CHUNK;
        let offset = index % CHUNK;
        let chunk = self.chunks[chunk_idx].get_or_init(|| {
            let mut slots = Vec::with_capacity(CHUNK);
            for _ in 0..CHUNK {
                slots.push(OnceLock::new());
            }
            slots.into_boxed_slice()
        });
        let ok = chunk[offset].set(value).is_ok();
        debug_assert!(ok, "ChunkedSlab slot {index} initialized more than once");
    }

    /// 无锁读取已初始化槽位 `index` 的不可变借用。
    #[inline]
    pub(crate) fn get(&self, index: usize) -> Option<&T> {
        let chunk_idx = index / CHUNK;
        let offset = index % CHUNK;
        self.chunks.get(chunk_idx)?.get()?.get(offset)?.get()
    }
}
