//! 响应式内核 2.0：100% Safe Rust SoA 存储、紧凑依赖键、侵入式双向链表与 6 态引擎。
//!
//! 本目录与 `zenui-runtime` 共用 `#![forbid(unsafe_code)]`，不引入额外第三方依赖：
//! - [`value_slot`]：24 B 安全内联值槽、24 B 延迟析构枚举与单次分配 `MemoComputeSlot`；
//! - [`compact_dep`]：4 B `CompactDep`、16 B `CompactFieldKey`、32 B 惰性 `FieldDepEntry` 与投影驻留表；
//! - [`link_arena`]：32 B 双向依赖边 arena 与零分配事务游标原地 diff；
//! - [`consumer_arena`]：32 B 绑定/编辑器消费者双向链表与 $O(1)$ 等值写快速路径；
//! - [`graph`] / [`engine`] / [`panic_lift`]：SoA 响应式图、6 态 Tarjan SCC 引擎与空捕获 panic 两阶段前沿复提。

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

pub(crate) mod compact_dep;
pub(crate) mod consumer_arena;
pub(crate) mod engine;
pub(crate) mod graph;
pub(crate) mod link_arena;
#[cfg(panic = "unwind")]
pub(crate) mod panic_lift;
pub(crate) mod value_slot;

#[cfg(test)]
mod tests;

/// 链表空句柄哨兵：槽位 0 保留为哨兵，使 24-bit 打包头字段以 `0` 表示空链。
pub(crate) const LINK_NONE: u32 = 0;

/// 消费者链表空句柄哨兵：槽位 0 保留为哨兵。
pub(crate) const CONSUMER_NONE: u32 = 0;

/// 选择器链表空句柄哨兵。
pub(crate) const SELECTOR_NONE: u32 = u32::MAX;

/// 24-bit 打包链表句柄的硬上限（单 runtime 最多 `16,777,215` 条并发边）。
pub(crate) const LINK_LIMIT: u32 = 1 << 24;

/// `CompactDep` 29-bit 索引负载硬上限（每类源最多 `536,870,912` 个槽位）。
pub(crate) const COMPACT_DEP_ID_LIMIT: u32 = 1 << 29;

/// 内联短 UTF-8 字符串最大字节数（严格按 `len <= 15` 分派，不看 `capacity()`）。
pub(crate) const SHORT_STR_MAX: usize = 15;

/// 轻量确定性乘加散列器，用于 runtime 内部整型/短结构稀疏索引表，避免 SipHash 开销且零外部依赖。
#[derive(Default)]
pub(crate) struct FxHasher {
    hash: u64,
}

impl FxHasher {
    const SEED: u64 = 0x517c_c1b7_2722_0a95;

    #[inline]
    fn add_to_hash(&mut self, value: u64) {
        self.hash = (self.hash.rotate_left(5) ^ value).wrapping_mul(Self::SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let chunk = u64::from_ne_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            self.add_to_hash(chunk);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let chunk = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            self.add_to_hash(u64::from(chunk));
            bytes = &bytes[4..];
        }
        if bytes.len() >= 2 {
            let chunk = u16::from_ne_bytes([bytes[0], bytes[1]]);
            self.add_to_hash(u64::from(chunk));
            bytes = &bytes[2..];
        }
        if let Some(&last) = bytes.first() {
            self.add_to_hash(u64::from(last));
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add_to_hash(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add_to_hash(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

pub(crate) type FxBuildHasher = BuildHasherDefault<FxHasher>;
pub(crate) type FxHashMap<K, V> = HashMap<K, V, FxBuildHasher>;
pub(crate) type FxHashSet<K> = HashSet<K, FxBuildHasher>;

#[inline]
pub(crate) fn fx_map<K, V>() -> FxHashMap<K, V> {
    HashMap::with_hasher(FxBuildHasher::default())
}

#[inline]
pub(crate) fn fx_set<K>() -> FxHashSet<K> {
    HashSet::with_hasher(FxBuildHasher::default())
}

// 核心数据层尺寸与对齐编译期契约（64-bit 目标）。
#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::{align_of, size_of};

    assert!(size_of::<compact_dep::CompactDep>() == 4);
    assert!(align_of::<compact_dep::CompactDep>() == 4);
    assert!(size_of::<Option<compact_dep::CompactDep>>() == 4);
    assert!(size_of::<compact_dep::CompactFieldKey>() == 16);
    assert!(align_of::<compact_dep::CompactFieldKey>() == 4);
    assert!(size_of::<compact_dep::FieldDepEntry>() == 32);
    assert!(align_of::<compact_dep::FieldDepEntry>() == 8);
    assert!(size_of::<value_slot::ValueSlot>() == 24);
    assert!(align_of::<value_slot::ValueSlot>() == 8);
    assert!(size_of::<value_slot::PendingDrop>() == 24);
    assert!(align_of::<value_slot::PendingDrop>() == 8);
    assert!(size_of::<link_arena::Link32>() == 32);
    assert!(align_of::<link_arena::Link32>() == 8);
    assert!(size_of::<consumer_arena::ConsumerLink>() == 32);
    assert!(align_of::<consumer_arena::ConsumerLink>() == 8);
    assert!(size_of::<graph::MemoHot16>() == 16);
    assert!(align_of::<graph::MemoHot16>() == 4);
    assert!(size_of::<graph::MemoValueSlot>() == 32);
    assert!(align_of::<graph::MemoValueSlot>() == 8);
    assert!(size_of::<graph::SignalHot16>() == 16);
    assert!(align_of::<graph::SignalHot16>() == 8);
    assert!(size_of::<graph::SignalCold>() == 32);
    assert!(align_of::<graph::SignalCold>() == 8);
    assert!(size_of::<graph::ComputingFrame>() == 32);
    assert!(align_of::<graph::ComputingFrame>() == 4);
    assert!(size_of::<graph::SccEntry>() == 8);
    assert!(align_of::<graph::SccEntry>() == 4);
};
