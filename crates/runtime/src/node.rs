//! UI 节点身份与固定布局原语。
//!
//! 公开元素身份 [`crate::NodeId`] 与呈现身份 [`PresentationKey`] 由
//! `zenui-presentation` 定义；本模块的 arena 与快照契约共用同一个
//! [`NodeRef`] 编码。`SlotArena` 维护节点槽位、generation 与父子兄弟链；
//! payload 与辅助列表由 runtime 的 `NodeArena`/`AuxArenas` 按
//! [`NodeSlot::payload`] 和 [`AuxHandles`] 存放。

#[cfg(test)]
use std::any::Any;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use zenui_core::model::RowSet;
use zenui_presentation::NodeRef;
use zenui_style::cascade::StyleSet;
use zenui_style::vocabulary::Role;
use zenui_style::{Color, Length, Opacity};

use crate::signal::{Memo, ReactiveValue, Signal};
use crate::store::Field;
use zenui_presentation::SnapshotNode;

use zenui_view::{Read, ReadFault, ReadIdentity};

/// 来源与字段身份定义位于 `zenui-view`；这里保持 `crate::node::*` 内部路径。
pub(crate) use zenui_view::{FieldKey, SourceRef};

/// 一棵已提交树的稳定键；单调分配、不复用。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TreeKey(u32);

impl TreeKey {
    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

/// 节点种类；结构节点在快照中透明，但保留自己的身份与子链。
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NodeKindTag {
    Element = 0,
    Text,
    Component,
    Show,
    For,
}

/// 节点子树脏位标志：沿父链向上传播并在已置位祖先处短路，供刷新阶段跳过干净子树。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct DirtyFlags(u8);

impl DirtyFlags {
    pub(crate) const NONE: Self = Self(0);
    /// 自身或后代存在待求值的 `Show` / `For` 结构触发。
    pub(crate) const SUBTREE_STRUCTURE: Self = Self(1 << 0);
    /// 自身或后代存在待求值的文本/属性/样式值绑定。
    pub(crate) const SUBTREE_VALUE: Self = Self(1 << 1);

    #[inline]
    pub(crate) const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    #[inline]
    pub(crate) fn insert(&mut self, flag: Self) {
        self.0 |= flag.0;
    }

    #[inline]
    pub(crate) fn remove(&mut self, flag: Self) {
        self.0 &= !flag.0;
    }
}

/// 一个已分配 UI 节点；payload 指向该 kind 自己的密集 arena。
///
/// 字段顺序固定为 64 B：3×u32 + kind/dirty + 2 B padding +
/// 6×8 B 指针。`snapshot` 保存该节点在当前已构建快照里的共享句柄，
/// 路径复制据此复用未变化的子树；槽位释放时清空。
#[repr(C)]
pub(crate) struct NodeSlot {
    pub(crate) payload: u32,
    pub(crate) generation: u32,
    pub(crate) tree: TreeKey,
    /// `None` 表示槽位空闲；generation 仍保留以拒绝旧引用。
    pub(crate) kind: Option<NodeKindTag>,
    /// 位标志留给后续脏路径优化；快照路径复制当前使用树级变更集。
    pub(crate) dirty: DirtyFlags,
    pub(crate) parent: Option<NodeRef>,
    pub(crate) first_child: Option<NodeRef>,
    pub(crate) last_child: Option<NodeRef>,
    pub(crate) prev_sibling: Option<NodeRef>,
    pub(crate) next_sibling: Option<NodeRef>,
    /// 元素/文本节点在已构建快照中的共享句柄；结构节点保持 `None`。
    pub(crate) snapshot: Cell<Option<Arc<SnapshotNode>>>,
}

const _: () = assert!(std::mem::size_of::<NodeSlot>() == 64);

impl fmt::Debug for NodeSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `Cell<Option<Arc<_>>>` 没有只读访问；临时取出再放回，只报告是否已缓存。
        let snapshot = self.snapshot.take();
        let cached = snapshot.is_some();
        self.snapshot.set(snapshot);
        f.debug_struct("NodeSlot")
            .field("payload", &self.payload)
            .field("generation", &self.generation)
            .field("tree", &self.tree)
            .field("kind", &self.kind)
            .field("dirty", &self.dirty)
            .field("parent", &self.parent)
            .field("first_child", &self.first_child)
            .field("last_child", &self.last_child)
            .field("prev_sibling", &self.prev_sibling)
            .field("next_sibling", &self.next_sibling)
            .field("snapshot_cached", &cached)
            .finish()
    }
}

impl NodeSlot {
    const fn vacant() -> Self {
        Self {
            payload: NO_PAYLOAD,
            generation: 1,
            tree: TreeKey::from_raw(0),
            kind: None,
            dirty: DirtyFlags::NONE,
            parent: None,
            first_child: None,
            last_child: None,
            prev_sibling: None,
            next_sibling: None,
            snapshot: Cell::new(None),
        }
    }
}

pub(crate) const NO_PAYLOAD: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NodeError {
    UnknownSlot {
        slot: u32,
    },
    Vacant {
        slot: u32,
    },
    StaleGeneration {
        slot: u32,
        live: u32,
        found: u32,
    },
    WrongKind {
        expected: NodeKindTag,
        found: NodeKindTag,
    },
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownSlot { slot } => write!(f, "node slot {slot} was never allocated"),
            Self::Vacant { slot } => write!(f, "node slot {slot} is vacant"),
            Self::StaleGeneration { slot, live, found } => write!(
                f,
                "node slot {slot} has generation {live}, reference has {found}"
            ),
            Self::WrongKind { expected, found } => {
                write!(f, "expected {expected:?} node, found {found:?}")
            }
        }
    }
}

impl std::error::Error for NodeError {}

/// 节点槽位、generation 与父子兄弟链的唯一权威。
pub(crate) struct SlotArena {
    slots: Vec<NodeSlot>,
    free: Vec<u32>,
    live: usize,
}

impl SlotArena {
    pub(crate) const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            live: 0,
        }
    }

    /// 插入节点并把 child 链到 `parent` 的末尾。
    pub(crate) fn insert(
        &mut self,
        kind: NodeKindTag,
        payload: u32,
        tree: TreeKey,
        parent: Option<NodeRef>,
    ) -> Result<NodeRef, NodeError> {
        if let Some(parent_ref) = parent {
            let parent_slot = self.get(parent_ref)?;
            debug_assert_eq!(
                parent_slot.tree, tree,
                "a child node must belong to its parent's tree"
            );
        }
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => {
                let slot = u32::try_from(self.slots.len()).expect("node arena exhausted");
                self.slots.push(NodeSlot::vacant());
                slot
            }
        };
        let generation = self.slots[slot as usize].generation;
        let node = NodeRef::new(slot, generation).expect("arena generations start at 1");
        let mut previous_sibling = None;
        if let Some(parent_ref) = parent {
            let parent_slot = self.get_mut(parent_ref)?;
            previous_sibling = parent_slot.last_child;
            parent_slot.last_child = Some(node);
            if parent_slot.first_child.is_none() {
                parent_slot.first_child = Some(node);
            }
        }
        if let Some(previous) = previous_sibling
            && let Ok(previous_slot) = self.get_mut(previous)
        {
            previous_slot.next_sibling = Some(node);
        }
        self.slots[slot as usize] = NodeSlot {
            payload,
            generation,
            tree,
            kind: Some(kind),
            dirty: DirtyFlags::NONE,
            parent,
            first_child: None,
            last_child: None,
            prev_sibling: previous_sibling,
            next_sibling: None,
            snapshot: Cell::new(None),
        };
        self.live += 1;
        Ok(node)
    }

    pub(crate) fn get(&self, node: NodeRef) -> Result<&NodeSlot, NodeError> {
        let slot = self.slot(node)?;
        if slot.kind.is_none() {
            return Err(NodeError::Vacant { slot: node.slot() });
        }
        Ok(slot)
    }

    pub(crate) fn get_mut(&mut self, node: NodeRef) -> Result<&mut NodeSlot, NodeError> {
        let generation = node.generation();
        let slot = self.slot_mut(node)?;
        if slot.kind.is_none() {
            return Err(NodeError::Vacant { slot: node.slot() });
        }
        debug_assert_eq!(slot.generation, generation);
        Ok(slot)
    }

    fn slot(&self, node: NodeRef) -> Result<&NodeSlot, NodeError> {
        let Some(slot) = self.slots.get(node.slot() as usize) else {
            return Err(NodeError::UnknownSlot { slot: node.slot() });
        };
        if slot.generation != node.generation() {
            return Err(NodeError::StaleGeneration {
                slot: node.slot(),
                live: slot.generation,
                found: node.generation(),
            });
        }
        Ok(slot)
    }

    fn slot_mut(&mut self, node: NodeRef) -> Result<&mut NodeSlot, NodeError> {
        let slot = node.slot();
        let Some(entry) = self.slots.get_mut(slot as usize) else {
            return Err(NodeError::UnknownSlot { slot });
        };
        if entry.generation != node.generation() {
            return Err(NodeError::StaleGeneration {
                slot,
                live: entry.generation,
                found: node.generation(),
            });
        }
        Ok(entry)
    }

    pub(crate) fn require_kind(
        &self,
        node: NodeRef,
        kind: NodeKindTag,
    ) -> Result<&NodeSlot, NodeError> {
        let slot = self.get(node)?;
        match slot.kind {
            Some(found) if found == kind => Ok(slot),
            Some(found) => Err(NodeError::WrongKind {
                expected: kind,
                found,
            }),
            None => Err(NodeError::Vacant { slot: node.slot() }),
        }
    }

    pub(crate) fn set_payload(&mut self, node: NodeRef, payload: u32) -> Result<(), NodeError> {
        self.get_mut(node)?.payload = payload;
        Ok(())
    }

    /// 沿父链向上置位脏标志；命中已置位的祖先立即停止，保持均摊 O(1)。
    pub(crate) fn propagate_dirty(&mut self, mut node: NodeRef, flag: DirtyFlags) {
        while let Ok(slot) = self.get_mut(node) {
            if slot.dirty.contains(flag) {
                break;
            }
            slot.dirty.insert(flag);
            let Some(parent) = slot.parent else {
                break;
            };
            node = parent;
        }
    }

    /// 沿父链无条件置位直至根节点；用于刷新中途跳过或异常后修复祖先链不变量。
    pub(crate) fn propagate_dirty_to_root(&mut self, mut node: NodeRef, flag: DirtyFlags) {
        while let Ok(slot) = self.get_mut(node) {
            slot.dirty.insert(flag);
            let Some(parent) = slot.parent else {
                break;
            };
            node = parent;
        }
    }

    #[inline]
    pub(crate) fn has_dirty(&self, node: NodeRef, flag: DirtyFlags) -> bool {
        self.get(node).is_ok_and(|slot| slot.dirty.contains(flag))
    }

    #[inline]
    pub(crate) fn clear_dirty(&mut self, node: NodeRef, flag: DirtyFlags) {
        if let Ok(slot) = self.get_mut(node) {
            slot.dirty.remove(flag);
        }
    }

    /// 释放节点并解除它与父/兄弟的链接；重复释放无操作。
    pub(crate) fn release(&mut self, node: NodeRef) {
        let Ok(slot) = self.get(node) else {
            return;
        };
        let parent = slot.parent;
        let previous = slot.prev_sibling;
        let next = slot.next_sibling;
        if let Some(previous) = previous
            && let Ok(previous_slot) = self.get_mut(previous)
        {
            previous_slot.next_sibling = next;
        }
        if let Some(next) = next
            && let Ok(next_slot) = self.get_mut(next)
        {
            next_slot.prev_sibling = previous;
        }
        if let Some(parent) = parent
            && let Ok(parent_slot) = self.get_mut(parent)
        {
            if parent_slot.first_child == Some(node) {
                parent_slot.first_child = next;
            }
            if parent_slot.last_child == Some(node) {
                parent_slot.last_child = previous;
            }
        }
        let index = node.slot() as usize;
        let generation = self.slots[index].generation;
        self.slots[index].kind = None;
        self.slots[index].payload = NO_PAYLOAD;
        self.slots[index].dirty = DirtyFlags::NONE;
        self.slots[index].parent = None;
        self.slots[index].first_child = None;
        self.slots[index].last_child = None;
        self.slots[index].prev_sibling = None;
        self.slots[index].next_sibling = None;
        self.slots[index].snapshot.set(None);
        self.live -= 1;
        if generation == u32::MAX {
            // 代际耗尽：该槽退休，不再复用。
            return;
        }
        self.slots[index].generation = generation + 1;
        self.free.push(node.slot());
    }

    /// 槽位编号是否曾被分配；用于把已释放身份判为 stale 而不是 unknown。
    pub(crate) fn slot_exists(&self, node: NodeRef) -> bool {
        (node.slot() as usize) < self.slots.len()
    }

    pub(crate) const fn live(&self) -> usize {
        self.live
    }

    pub(crate) fn storage_len(&self) -> usize {
        self.slots.len()
    }
}

/// 按句柄索引的密集 payload arena；句柄由调用方按 kind 保存。
pub(crate) struct Pool<T> {
    values: Vec<Option<T>>,
    free: Vec<u32>,
    live: usize,
}

impl<T> Pool<T> {
    pub(crate) const fn new() -> Self {
        Self {
            values: Vec::new(),
            free: Vec::new(),
            live: 0,
        }
    }

    pub(crate) fn reserve(&mut self, value: T) -> u32 {
        match self.free.pop() {
            Some(slot) => {
                self.values[slot as usize] = Some(value);
                self.live += 1;
                slot
            }
            None => {
                let slot = u32::try_from(self.values.len()).expect("payload arena exhausted");
                self.values.push(Some(value));
                self.live += 1;
                slot
            }
        }
    }

    pub(crate) fn get(&self, slot: u32) -> Option<&T> {
        self.values.get(slot as usize).and_then(Option::as_ref)
    }

    pub(crate) fn get_mut(&mut self, slot: u32) -> Option<&mut T> {
        self.values.get_mut(slot as usize).and_then(Option::as_mut)
    }

    pub(crate) fn release(&mut self, slot: u32) -> Option<T> {
        let value = self.values.get_mut(slot as usize)?.take()?;
        self.live -= 1;
        self.free.push(slot);
        Some(value)
    }

    /// 临时借出 payload 而不归还槽位；刷新期间使用，guard 负责放回。
    pub(crate) fn take(&mut self, slot: u32) -> Option<T> {
        self.values.get_mut(slot as usize)?.take()
    }

    pub(crate) fn put(&mut self, slot: u32, value: T) {
        debug_assert!(
            self.values.get(slot as usize).is_some_and(Option::is_none),
            "a taken payload slot is vacant"
        );
        self.values[slot as usize] = Some(value);
    }

    pub(crate) const fn live(&self) -> usize {
        self.live
    }

    pub(crate) fn live_values(&self) -> impl Iterator<Item = &T> + '_ {
        self.values.iter().flatten()
    }

    pub(crate) fn storage_len(&self) -> usize {
        self.values.len()
    }
}

macro_rules! list_id {
    ($($name:ident),+ $(,)?) => {
        $(
            #[derive(Clone, Copy, PartialEq, Eq, Debug)]
            pub(crate) struct $name(u32);

            impl $name {
                pub(crate) const fn from_raw(raw: u32) -> Self {
                    Self(raw)
                }

                pub(crate) const fn raw(self) -> u32 {
                    self.0
                }
            }
        )+
    };
}

list_id!(
    AttrListId,
    EventListId,
    EditStateId,
    BindingListId,
    SemanticsId,
);

/// 一个元素在辅助 arena 中的句柄集合。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct AuxHandles {
    pub(crate) attrs: AttrListId,
    pub(crate) style_set: StyleSet,
    pub(crate) events: EventListId,
    pub(crate) edit: EditStateId,
    pub(crate) bindings: BindingListId,
    pub(crate) semantics: SemanticsId,
}

/// 注册表内的 tag 下标；字符串本身由 runtime 的注册表持有。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct TagId(u16);

impl TagId {
    pub(crate) fn from_index(index: usize) -> Self {
        Self(u16::try_from(index).expect("tag registry exhausted"))
    }

    pub(crate) const fn raw(self) -> u16 {
        self.0
    }
}

/// 元素标志位；本切片只有默认值，后续切片按位扩展。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ElementFlags(u8);

impl ElementFlags {
    pub(crate) const NONE: Self = Self(0);
}

/// 元素 payload：只存 tag、flags、owner 与外部 arena 句柄（≤96 B）。
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ElementData {
    pub(crate) tag: TagId,
    pub(crate) flags: ElementFlags,
    pub(crate) owner: u32,
    pub(crate) aux: AuxHandles,
}

const _: () = assert!(std::mem::size_of::<ElementData>() <= 96);

/// 绑定槽的稳定 part 判别式。
///
/// 结构触发排在最前，保证补丁应用时结构先于值。属性名与样式属性都来自
/// 宏的静态 token，因此可以直接作为稳定键。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum BindingPart {
    ShowWhen,
    ForEach,
    Text,
    Attr(&'static str),
    CssStyle(&'static str, u16),
    Class(u16),
}

impl BindingPart {
    const fn rank(self) -> u8 {
        match self {
            Self::ShowWhen => 0,
            Self::ForEach => 1,
            Self::Text => 2,
            Self::Attr(_) => 3,
            Self::CssStyle(_, _) => 4,
            Self::Class(_) => 5,
        }
    }
}

impl Ord for BindingPart {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.rank()
            .cmp(&other.rank())
            .then_with(|| match (self, other) {
                (Self::Attr(left), Self::Attr(right)) => left.cmp(right),
                (Self::CssStyle(left, li), Self::CssStyle(right, ri)) => {
                    left.cmp(right).then_with(|| li.cmp(ri))
                }
                (Self::Class(left), Self::Class(right)) => left.cmp(right),
                _ => std::cmp::Ordering::Equal,
            })
    }
}

impl PartialOrd for BindingPart {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// `BindingPart` 在绑定列表中的 16-bit 注册值。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct PartId(u16);

impl PartId {
    pub(crate) const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    pub(crate) const fn raw(self) -> u16 {
        self.0
    }
}

/// once 来源的诊断 id；不携带值。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OnceOrigin(u32);

impl OnceOrigin {
    pub(crate) const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

/// 来源描述；最后已提交值只在 `BindingSlot::current`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadSlot {
    /// 挂载时直接写入的静态值；无依赖，永不重算。
    Static,
    /// 显式一次快照；保留诊断来源但不参与订阅。
    Once(OnceOrigin),
    /// `Signal` 来源；动态求值并注册依赖。
    Signal(SourceRef),
    /// `Memo` 来源；动态求值并注册依赖。
    Memo(SourceRef),
    /// Store 字段来源；读取可能返回 `FieldError`。
    Field(FieldKey),
}

impl ReadSlot {
    /// 静态/once 值在挂载时写入 current，永不重算。
    pub const fn is_static(self) -> bool {
        matches!(self, Self::Static | Self::Once(_))
    }

    /// 动态来源的依赖键；静态/once 不参与订阅。
    pub(crate) const fn dep_key(self) -> Option<crate::context::DepKey> {
        match self {
            Self::Static | Self::Once(_) => None,
            Self::Signal(source) => Some(crate::context::DepKey::Signal(source.id)),
            Self::Memo(source) => Some(crate::context::DepKey::Memo(source.id)),
            Self::Field(key) => Some(crate::context::DepKey::Field(key)),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// 测试用：本轮动态绑定求值次数；用于证明同一 binding 每轮最多求值一次。
    static BINDING_EVALUATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_binding_evaluations() -> u64 {
    BINDING_EVALUATIONS.with(|count| count.replace(0))
}

impl ReadSlot {
    /// 求值一个动态绑定源；`Static`/`Once` 的值只在挂载时写入，调用方跳过。
    ///
    /// `Field` 缺失、已释放的源、memo 毒化与 memo 环都返回 typed fault；
    /// 绑定槽保留最后已提交值，刷新边界把 fault 记入 `RefreshReport`。
    pub fn evaluate<T>(self) -> zenui_view::ReadValue<T>
    where
        T: BindingValue,
    {
        #[cfg(test)]
        BINDING_EVALUATIONS.with(|count| count.set(count.get() + 1));
        match self {
            Self::Static | Self::Once(_) => {
                unreachable!("a static binding slot is written once at mount")
            }
            Self::Signal(source) => match Signal::<T>::from_source(source).try_get_once() {
                Ok(value) => zenui_view::ReadValue::Value(value),
                Err(fault) => zenui_view::ReadValue::Fault(fault),
            },
            Self::Memo(source) => match Memo::<T>::from_source(source).try_read_binding() {
                Ok(value) => zenui_view::ReadValue::Value(value),
                Err(fault) => zenui_view::ReadValue::Fault(fault),
            },
            Self::Field(key) => match Field::<T>::from_key(key).read_value(false) {
                Ok(value) => zenui_view::ReadValue::Value(value),
                Err(error) => zenui_view::ReadValue::Fault(ReadFault::FieldMissing(error)),
            },
        }
    }

    /// 值绑定的写入尝试代数；静态来源没有写入路径。
    ///
    /// Signal/Field 的相等写入也推进它，文本编辑器据此辨认“处理器处理过
    /// 这次编辑”；普通绑定用 [`ReadSlot::change_epoch`] 跳过相等写入。
    pub(crate) fn epoch(self, state: &crate::runtime::State) -> Option<u64> {
        match self {
            Self::Static | Self::Once(_) => None,
            Self::Signal(source) => Some(state.source_write_epoch(source)),
            Self::Memo(source) => Some(state.source_memo_revision(source)),
            Self::Field(key) => Some(state.field_write_epoch(key)),
        }
    }

    /// 来源 memo 是否仍有未结算的脏状态。
    ///
    /// 值变化代数只在 memo 完成计算后推进；dirty 但尚未结算的 memo 必须
    /// 通过绑定求值触发的读取路径补救，不能按代数相等跳过。
    pub(crate) fn is_dirty(self, state: &crate::runtime::State) -> bool {
        let Self::Memo(source) = self else {
            return false;
        };
        state.memos.get(source.id as usize).is_none_or(|cell| {
            cell.word.disposed()
                || cell.generation != source.generation
                || cell.word.dirty()
                || cell.word.computing()
        }) || state.memo_deps_unsettled(source.id)
    }

    /// 来源是否已经释放；释放不推进值变化代数，跳过求值前必须单独检查。
    ///
    /// 槽位复用后旧来源描述与新槽位代际不一致，同样按已释放处理。
    pub(crate) fn is_disposed(self, state: &crate::runtime::State) -> bool {
        match self {
            Self::Static | Self::Once(_) => false,
            Self::Signal(source) => state
                .signals
                .get(source.id as usize)
                .is_none_or(|cell| cell.disposed || cell.generation != source.generation),
            Self::Memo(source) => state
                .memos
                .get(source.id as usize)
                .is_none_or(|cell| cell.word.disposed() || cell.generation != source.generation),
            Self::Field(_) => false,
        }
    }

    /// 值变化代数：只有值真的改变才推进。
    ///
    /// 绑定刷新用它判断能否跳过求值；memo 的相等重算不推进 revision，
    /// 因此下游绑定也不需要重算。
    pub(crate) fn change_epoch(self, state: &crate::runtime::State) -> Option<u64> {
        match self {
            Self::Static | Self::Once(_) => None,
            Self::Signal(source) => Some(
                // 槽位复用后旧来源不再对应任何写入代数；按 0 处理，实际
                // 拦截由 is_disposed 的代际校验完成。
                if state
                    .signals
                    .get(source.id as usize)
                    .is_none_or(|cell| cell.disposed || cell.generation != source.generation)
                {
                    0
                } else {
                    state
                        .write_epochs
                        .get(&crate::context::DepKey::Signal(source.id))
                        .copied()
                        .unwrap_or(0)
                },
            ),
            Self::Memo(source) => Some(state.source_memo_revision(source)),
            Self::Field(key) => Some(
                state
                    .write_epochs
                    .get(&crate::context::DepKey::Field(key))
                    .copied()
                    .unwrap_or(0),
            ),
        }
    }
}

/// 一个绑定槽；`current` 是最后已提交值的唯一权威。
///
/// `last_epoch` 的 +1 编码是跳过求值的有意预算：`Option<u64>` 需要 16 B，
/// 编码后固定 8 B。这是已接受的例外，不再以牺牲跳过求值语义为代价压缩。
#[derive(Clone, Debug, PartialEq)]
pub struct BindingSlot<T> {
    pub(crate) source: ReadSlot,
    pub current: Option<T>,
    /// 本次求值失败；可与 `current` 同时存在。
    pub(crate) fault: Option<ReadFault>,
    pub(crate) generation: u32,
    /// 上次成功求值时的源代数 + 1；0 表示从未结算。
    ///
    /// 用 +1 编码而不是 `Option<u64>`，保持槽位 8 B 增量。代数回绕到
    /// `u64::MAX + 1 == 0` 时只多求值一次，语义不受影响。
    pub(crate) last_epoch: u64,
}

/// 基础槽头（`T = ()`）的固定预算；`last_epoch` 的 8 B 增量见上。
const _: () = assert!(std::mem::size_of::<BindingSlot<()>>() == 72);

impl<T> BindingSlot<T> {
    fn new(
        source: ReadSlot,
        current: Option<T>,
        fault: Option<ReadFault>,
        generation: u32,
    ) -> Self {
        Self {
            source,
            current,
            fault,
            generation,
            last_epoch: 0,
        }
    }

    /// 上次成功结算的源代数；从未结算时为 `None`。
    pub(crate) fn last_epoch(&self) -> Option<u64> {
        self.last_epoch.checked_sub(1)
    }

    /// 记录一次成功结算；故障求值不记录，下一轮仍会重试。
    pub(crate) fn record_epoch(&mut self, epoch: u64) {
        self.last_epoch = epoch.wrapping_add(1);
    }
}

/// 8 B 打包引用：table u8 + slot u24 + generation u32。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct BindingRef(u64);

impl BindingRef {
    const SLOT_BITS: u32 = 24;
    const SLOT_MASK: u64 = (1 << Self::SLOT_BITS) - 1;

    pub(crate) fn new(table: u8, slot: u32, generation: u32) -> Option<Self> {
        if generation == 0 || u64::from(slot) > Self::SLOT_MASK {
            return None;
        }
        Some(Self(
            (u64::from(table) << 56) | (u64::from(slot) << 32) | u64::from(generation),
        ))
    }

    #[cfg(test)]
    pub(crate) const fn raw(self) -> u64 {
        self.0
    }

    #[cfg(test)]
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    pub(crate) const fn table(self) -> u8 {
        (self.0 >> 56) as u8
    }

    pub(crate) const fn slot(self) -> u32 {
        ((self.0 >> 32) & Self::SLOT_MASK) as u32
    }

    pub(crate) const fn generation(self) -> u32 {
        self.0 as u32
    }
}

const _: () = assert!(std::mem::size_of::<BindingRef>() == 8);
const _: () = assert!(std::mem::size_of::<(PartId, BindingRef)>() == 16);

const TEXT_TABLE: u8 = 0;
const BOOL_TABLE: u8 = 1;
const COLOR_TABLE: u8 = 2;
const LENGTH_TABLE: u8 = 3;
const OPACITY_TABLE: u8 = 4;
const ROW_SET_TABLE: u8 = 5;
const ROLE_TABLE: u8 = 6;
const OPT_TEXT_TABLE: u8 = 7;

enum BindingCell<T> {
    Live(BindingSlot<T>),
    Vacant { generation: u32 },
}

/// 单一值类型的绑定槽表；释放推进 generation，旧 `BindingRef` 失效。
pub struct BindingArena<T> {
    cells: Vec<BindingCell<T>>,
    free: Vec<u32>,
    live: usize,
}

impl<T: BindingValue> BindingArena<T> {
    /// live 槽头与值自身的堆字节；共享投影的数据不计入。
    pub(crate) fn memory_bytes(&self) -> usize {
        self.cells
            .iter()
            .filter_map(|cell| match cell {
                BindingCell::Live(slot) => Some(slot),
                BindingCell::Vacant { .. } => None,
            })
            .map(|slot| {
                std::mem::size_of::<BindingSlot<T>>()
                    + slot.current.as_ref().map_or(0, T::heap_bytes)
            })
            .sum()
    }

    pub(crate) fn storage_len(&self) -> usize {
        self.cells.len()
    }
}

impl<T> BindingArena<T> {
    const fn new() -> Self {
        Self {
            cells: Vec::new(),
            free: Vec::new(),
            live: 0,
        }
    }

    fn insert(
        &mut self,
        table: u8,
        source: ReadSlot,
        current: Option<T>,
        fault: Option<ReadFault>,
    ) -> BindingRef {
        match self.free.pop() {
            Some(slot) => {
                let generation = match &self.cells[slot as usize] {
                    BindingCell::Vacant { generation } => *generation,
                    BindingCell::Live(_) => unreachable!("a free binding slot is vacant"),
                };
                let reference = BindingRef::new(table, slot, generation)
                    .expect("a reusable binding slot is encodable");
                self.cells[slot as usize] =
                    BindingCell::Live(BindingSlot::new(source, current, fault, generation));
                self.live += 1;
                reference
            }
            None => {
                let slot = u32::try_from(self.cells.len()).expect("binding arena exhausted");
                let reference =
                    BindingRef::new(table, slot, 1).expect("the binding arena fits 24-bit slots");
                self.cells.push(BindingCell::Live(BindingSlot::new(
                    source, current, fault, 1,
                )));
                self.live += 1;
                reference
            }
        }
    }

    fn get(&self, reference: BindingRef) -> Option<&BindingSlot<T>> {
        match self.cells.get(reference.slot() as usize)? {
            BindingCell::Live(slot) if slot.generation == reference.generation() => Some(slot),
            _ => None,
        }
    }

    fn get_mut(&mut self, reference: BindingRef) -> Option<&mut BindingSlot<T>> {
        match self.cells.get_mut(reference.slot() as usize)? {
            BindingCell::Live(slot) if slot.generation == reference.generation() => Some(slot),
            _ => None,
        }
    }

    fn release(&mut self, reference: BindingRef) -> Option<BindingSlot<T>> {
        let cell = self.cells.get_mut(reference.slot() as usize)?;
        let BindingCell::Live(slot) = cell else {
            return None;
        };
        if slot.generation != reference.generation() {
            return None;
        }
        let generation = slot.generation;
        let BindingCell::Live(value) = std::mem::replace(
            cell,
            BindingCell::Vacant {
                generation: generation.wrapping_add(1),
            },
        ) else {
            unreachable!("the cell was just observed live");
        };
        self.live -= 1;
        if generation != u32::MAX {
            self.free.push(reference.slot());
        }
        Some(value)
    }

    pub(crate) const fn live(&self) -> usize {
        self.live
    }

    /// 测试/差分 oracle：按槽位顺序枚举 live 值；generation 来自槽位本身。
    #[cfg(feature = "test-support")]
    pub(crate) fn live_slots(&self) -> impl Iterator<Item = (u32, u32, &BindingSlot<T>)> + '_ {
        self.cells
            .iter()
            .enumerate()
            .filter_map(|(slot, cell)| match cell {
                BindingCell::Live(value) => {
                    let slot = u32::try_from(slot).expect("binding slot index fits u32");
                    Some((slot, value.generation, value))
                }
                BindingCell::Vacant { .. } => None,
            })
    }
}

/// 让 `BindingTable` 按值类型分表；`PartId` 决定类型，`BindingRef.table` 必须匹配。
///
/// `ReactiveValue` 是超 trait：绑定源与 memo 使用同一套值语义相等。
pub trait BindingValue: ReactiveValue + PartialEq + 'static {
    /// 该值类型在 [`BindingTable`] 中的 arena 编号。
    ///
    /// 每个 `BindingRef` 的 `PartId` 决定值类型，查表时编号必须匹配，
    /// 否则不会命中槽位。
    const TABLE: u8;

    /// 只读访问该值类型的 arena。
    fn arena(table: &BindingTable) -> &BindingArena<Self>;

    /// 可变访问该值类型的 arena。
    fn arena_mut(table: &mut BindingTable) -> &mut BindingArena<Self>;

    /// 已提交值自身的堆字节；槽头由调用方按 `BindingSlot<T>` 计入。
    ///
    /// 共享投影（`RowSet`）返回 0：它的数据单独计预算，所有槽只持有句柄。
    fn heap_bytes(_value: &Self) -> usize {
        0
    }
}

macro_rules! binding_value {
    ($type:ty, $table:expr, $field:ident) => {
        impl BindingValue for $type {
            const TABLE: u8 = $table;

            fn arena(table: &BindingTable) -> &BindingArena<Self> {
                &table.$field
            }

            fn arena_mut(table: &mut BindingTable) -> &mut BindingArena<Self> {
                &mut table.$field
            }
        }
    };
    ($type:ty, $table:expr, $field:ident, heap = $heap:expr) => {
        impl BindingValue for $type {
            const TABLE: u8 = $table;

            fn arena(table: &BindingTable) -> &BindingArena<Self> {
                &table.$field
            }

            fn arena_mut(table: &mut BindingTable) -> &mut BindingArena<Self> {
                &mut table.$field
            }

            fn heap_bytes(value: &Self) -> usize {
                $heap(value)
            }
        }
    };
}

binding_value!(
    String,
    TEXT_TABLE,
    text,
    heap = |value: &String| value.capacity()
);
binding_value!(bool, BOOL_TABLE, bools);
binding_value!(Color, COLOR_TABLE, colors);
binding_value!(Length, LENGTH_TABLE, lengths);
binding_value!(Opacity, OPACITY_TABLE, opacities);
binding_value!(RowSet, ROW_SET_TABLE, row_sets);
binding_value!(Role, ROLE_TABLE, roles);
binding_value!(
    Option<String>,
    OPT_TEXT_TABLE,
    opt_text,
    heap = |value: &Option<String>| value.as_ref().map_or(0, String::capacity)
);

/// 绑定槽的值类型；由 `BindingRef.table` 决定，读取方据此还原 typed 槽。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum BindingType {
    Text,
    OptText,
    Bool,
    Color,
    Length,
    Opacity,
    RowSet,
    Role,
}

/// 每棵树一份的绑定表；元素只存 `BindingListId`，Show/For 存直接 ref。
pub struct BindingTable {
    text: BindingArena<String>,
    opt_text: BindingArena<Option<String>>,
    bools: BindingArena<bool>,
    colors: BindingArena<Color>,
    lengths: BindingArena<Length>,
    opacities: BindingArena<Opacity>,
    row_sets: BindingArena<RowSet>,
    roles: BindingArena<Role>,
    parts: Vec<BindingPart>,
    part_ids: BTreeMap<BindingPart, PartId>,
    next_once: u32,
}

impl BindingTable {
    pub(crate) const fn new() -> Self {
        Self {
            text: BindingArena::new(),
            opt_text: BindingArena::new(),
            bools: BindingArena::new(),
            colors: BindingArena::new(),
            lengths: BindingArena::new(),
            opacities: BindingArena::new(),
            row_sets: BindingArena::new(),
            roles: BindingArena::new(),
            parts: Vec::new(),
            part_ids: BTreeMap::new(),
            next_once: 0,
        }
    }

    pub(crate) fn insert<T: BindingValue>(
        &mut self,
        source: ReadSlot,
        current: Option<T>,
        fault: Option<ReadFault>,
    ) -> BindingRef {
        T::arena_mut(self).insert(T::TABLE, source, current, fault)
    }

    pub(crate) fn once_origin(&mut self) -> OnceOrigin {
        let origin = OnceOrigin::from_raw(self.next_once);
        self.next_once = self.next_once.wrapping_add(1);
        origin
    }

    /// 注册 part 并返回稳定 id；同一 part 复用同一 id。
    pub(crate) fn part_id(&mut self, part: BindingPart) -> PartId {
        if let Some(id) = self.part_ids.get(&part) {
            return *id;
        }
        let id = PartId::from_raw(
            u16::try_from(self.parts.len()).expect("binding part registry exhausted"),
        );
        self.parts.push(part);
        self.part_ids.insert(part, id);
        id
    }

    #[cfg(test)]
    pub(crate) fn part(&self, id: PartId) -> Option<BindingPart> {
        self.parts.get(id.raw() as usize).copied()
    }

    pub(crate) fn slot<T: BindingValue>(&self, reference: BindingRef) -> Option<&BindingSlot<T>> {
        if reference.table() != T::TABLE {
            return None;
        }
        T::arena(self).get(reference)
    }

    /// 按引用取可变绑定槽；引用所属 table 与 `T::TABLE` 不匹配时为 `None`。
    pub fn slot_mut<T: BindingValue>(
        &mut self,
        reference: BindingRef,
    ) -> Option<&mut BindingSlot<T>> {
        if reference.table() != T::TABLE {
            return None;
        }
        T::arena_mut(self).get_mut(reference)
    }

    /// 任意类型槽位的上次结算代数；`None` 表示从未结算或引用已过期。
    pub(crate) fn last_epoch(&self, reference: BindingRef) -> Option<u64> {
        match reference.table() {
            TEXT_TABLE => self.text.get(reference).and_then(BindingSlot::last_epoch),
            BOOL_TABLE => self.bools.get(reference).and_then(BindingSlot::last_epoch),
            COLOR_TABLE => self.colors.get(reference).and_then(BindingSlot::last_epoch),
            LENGTH_TABLE => self
                .lengths
                .get(reference)
                .and_then(BindingSlot::last_epoch),
            OPACITY_TABLE => self
                .opacities
                .get(reference)
                .and_then(BindingSlot::last_epoch),
            ROW_SET_TABLE => self
                .row_sets
                .get(reference)
                .and_then(BindingSlot::last_epoch),
            ROLE_TABLE => self.roles.get(reference).and_then(BindingSlot::last_epoch),
            OPT_TEXT_TABLE => self
                .opt_text
                .get(reference)
                .and_then(BindingSlot::last_epoch),
            _ => None,
        }
    }

    /// 槽位是否带着上次求值的 fault；fault 存在时每轮重试。
    pub(crate) fn has_fault(&self, reference: BindingRef) -> bool {
        match reference.table() {
            TEXT_TABLE => self
                .text
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            BOOL_TABLE => self
                .bools
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            COLOR_TABLE => self
                .colors
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            LENGTH_TABLE => self
                .lengths
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            OPACITY_TABLE => self
                .opacities
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            ROW_SET_TABLE => self
                .row_sets
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            ROLE_TABLE => self
                .roles
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            OPT_TEXT_TABLE => self
                .opt_text
                .get(reference)
                .is_some_and(|slot| slot.fault.is_some()),
            _ => false,
        }
    }

    /// 记录一次成功结算的源代数；静态/once 槽不参与。
    pub(crate) fn record_epoch(&mut self, reference: BindingRef, epoch: u64) {
        match reference.table() {
            TEXT_TABLE => {
                if let Some(slot) = self.text.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            BOOL_TABLE => {
                if let Some(slot) = self.bools.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            COLOR_TABLE => {
                if let Some(slot) = self.colors.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            LENGTH_TABLE => {
                if let Some(slot) = self.lengths.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            OPACITY_TABLE => {
                if let Some(slot) = self.opacities.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            ROW_SET_TABLE => {
                if let Some(slot) = self.row_sets.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            ROLE_TABLE => {
                if let Some(slot) = self.roles.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            OPT_TEXT_TABLE => {
                if let Some(slot) = self.opt_text.get_mut(reference) {
                    slot.record_epoch(epoch);
                }
            }
            _ => {}
        }
    }

    /// 释放任意类型的槽；`false` 表示 ref 已过期或类型不可识别。
    pub(crate) fn release(&mut self, reference: BindingRef) -> bool {
        match reference.table() {
            TEXT_TABLE => self.text.release(reference).is_some(),
            BOOL_TABLE => self.bools.release(reference).is_some(),
            COLOR_TABLE => self.colors.release(reference).is_some(),
            LENGTH_TABLE => self.lengths.release(reference).is_some(),
            OPACITY_TABLE => self.opacities.release(reference).is_some(),
            ROW_SET_TABLE => self.row_sets.release(reference).is_some(),
            ROLE_TABLE => self.roles.release(reference).is_some(),
            OPT_TEXT_TABLE => self.opt_text.release(reference).is_some(),
            _ => false,
        }
    }

    /// 引用是否落在文本表；属性快照据此选择值类型。
    pub(crate) fn is_text(&self, reference: BindingRef) -> bool {
        reference.table() == TEXT_TABLE
    }

    /// 引用是否落在布尔表。
    pub(crate) fn is_bool(&self, reference: BindingRef) -> bool {
        reference.table() == BOOL_TABLE
    }

    /// 引用是否落在可选文本表。
    pub(crate) fn is_opt_text(&self, reference: BindingRef) -> bool {
        reference.table() == OPT_TEXT_TABLE
    }

    /// 引用是否落在角色表。
    pub(crate) fn is_role(&self, reference: BindingRef) -> bool {
        reference.table() == ROLE_TABLE
    }

    /// 引用的值类型；未知表或过期引用返回 `None`。
    pub(crate) fn kind(&self, reference: BindingRef) -> Option<BindingType> {
        Some(match reference.table() {
            TEXT_TABLE => BindingType::Text,
            OPT_TEXT_TABLE => BindingType::OptText,
            BOOL_TABLE => BindingType::Bool,
            COLOR_TABLE => BindingType::Color,
            LENGTH_TABLE => BindingType::Length,
            OPACITY_TABLE => BindingType::Opacity,
            ROW_SET_TABLE => BindingType::RowSet,
            ROLE_TABLE => BindingType::Role,
            _ => return None,
        })
    }

    /// 来源描述；类型擦除后按表分派，求值方按 [`BindingTable::kind`] 还原类型。
    pub(crate) fn read_slot(&self, reference: BindingRef) -> Option<ReadSlot> {
        match reference.table() {
            TEXT_TABLE => self.slot::<String>(reference).map(|slot| slot.source),
            OPT_TEXT_TABLE => self
                .slot::<Option<String>>(reference)
                .map(|slot| slot.source),
            BOOL_TABLE => self.slot::<bool>(reference).map(|slot| slot.source),
            COLOR_TABLE => self.slot::<Color>(reference).map(|slot| slot.source),
            LENGTH_TABLE => self.slot::<Length>(reference).map(|slot| slot.source),
            OPACITY_TABLE => self.slot::<Opacity>(reference).map(|slot| slot.source),
            ROW_SET_TABLE => self.slot::<RowSet>(reference).map(|slot| slot.source),
            ROLE_TABLE => self.slot::<Role>(reference).map(|slot| slot.source),
            _ => None,
        }
    }

    /// 已提交文本；`None` 表示首次求值尚未成功。
    pub(crate) fn text_current(&self, reference: BindingRef) -> Option<&str> {
        self.slot::<String>(reference)
            .and_then(|slot| slot.current.as_deref())
    }

    /// 已提交可选文本；外层 `None` 表示尚未提交，内层 `None` 表示显式省略该属性。
    pub(crate) fn opt_text_current(&self, reference: BindingRef) -> Option<Option<&str>> {
        self.slot::<Option<String>>(reference)
            .and_then(|slot| slot.current.as_ref().map(Option::as_deref))
    }

    /// 已提交布尔值；`None` 表示首次求值尚未成功。
    pub(crate) fn bool_current(&self, reference: BindingRef) -> Option<bool> {
        self.slot::<bool>(reference).and_then(|slot| slot.current)
    }

    /// 已提交类型化角色；`None` 表示首次求值尚未成功。
    pub(crate) fn role_current(&self, reference: BindingRef) -> Option<Role> {
        self.slot::<Role>(reference).and_then(|slot| slot.current)
    }

    pub(crate) fn live(&self) -> usize {
        self.text.live()
            + self.opt_text.live()
            + self.bools.live()
            + self.colors.live()
            + self.lengths.live()
            + self.opacities.live()
            + self.row_sets.live()
            + self.roles.live()
    }

    /// 已提交绑定值的槽头与字符串堆字节；`RowSet` 数据单独计预算。
    pub(crate) fn memory_bytes(&self) -> usize {
        self.text.memory_bytes()
            + self.opt_text.memory_bytes()
            + self.bools.memory_bytes()
            + self.colors.memory_bytes()
            + self.lengths.memory_bytes()
            + self.opacities.memory_bytes()
            + self.row_sets.memory_bytes()
            + self.roles.memory_bytes()
    }

    pub(crate) fn storage_len(&self) -> usize {
        self.text.storage_len()
            + self.opt_text.storage_len()
            + self.bools.storage_len()
            + self.colors.storage_len()
            + self.lengths.storage_len()
            + self.opacities.storage_len()
            + self.row_sets.storage_len()
            + self.roles.storage_len()
    }

    /// 测试/差分 oracle：枚举一种值类型的全部 live 槽。
    ///
    /// 返回已提交值、来源与 fault。静态/once 槽没有可重算的来源，调用方跳过
    /// 它们的重新求值；它们渲染出的快照仍由参考挂载比较覆盖。
    #[cfg(feature = "test-support")]
    pub fn oracle_entries<T: BindingValue>(
        &self,
    ) -> Vec<(BindingRef, ReadSlot, Option<T>, Option<ReadFault>)> {
        T::arena(self)
            .live_slots()
            .map(|(slot, generation, value)| {
                let reference = BindingRef::new(T::TABLE, slot, generation)
                    .expect("a live binding slot encodes");
                (
                    reference,
                    value.source,
                    value.current.clone(),
                    value.fault.clone(),
                )
            })
            .collect()
    }
}

/// 元素的稳定绑定索引；按 `PartId` 排序，同一 part 最多一项。
#[derive(Clone, Debug, Default)]
pub(crate) struct BindingList {
    entries: Vec<(PartId, BindingRef)>,
}

impl BindingList {
    /// 列表头与 `(PartId, BindingRef)` 条目的堆字节。
    pub(crate) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.entries.capacity() * std::mem::size_of::<(PartId, BindingRef)>()
    }

    /// 写入一个 part；返回被替换的旧引用，调用方必须把它归还绑定表。
    ///
    /// 正常挂载按 part 去重，替换只用于防御未来新增的写入路径。
    pub(crate) fn insert(&mut self, part: PartId, binding: BindingRef) -> Option<BindingRef> {
        match self.entries.binary_search_by_key(&part, |(part, _)| *part) {
            Ok(index) => Some(std::mem::replace(&mut self.entries[index].1, binding)),
            Err(index) => {
                self.entries.insert(index, (part, binding));
                None
            }
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (PartId, BindingRef)> + '_ {
        self.entries.iter().copied()
    }
}

/// 一个 part 在本 turn 的已提交变化（仅测试期检查补丁去重与顺序不变量）。
///
/// 生产构建不消费补丁日志，因此在非测试配置下 [`BindingPatchLog`] 退化为零大小空实现，
/// 消除每次绑定提交时的双份 `Box<dyn Any>`、`BTreeMap` 维护与丢弃前排序开销。
#[cfg(test)]
pub(crate) struct BindingPatch {
    pub(crate) tree: TreeKey,
    pub(crate) node: NodeRef,
    pub(crate) part: BindingPart,
    pub(crate) old: Option<Box<dyn Any>>,
    pub(crate) new: Option<Box<dyn Any>>,
    /// 值不变但求值失败时的 typed fault；本 turn 的即时诊断走
    /// `RefreshReport.faults`，fault-only 变化不单独生成补丁。
    pub(crate) fault: Option<ReadFault>,
}

/// 补丁日志在某个时刻的标记；拟议结构失败时回滚到它。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BindingPatchMark(#[cfg(test)] usize);

/// 一个 turn 内按 `(tree, node, part)` 去重的补丁记录（生产构建为零开销空操作）。
#[cfg(test)]
#[derive(Default)]
pub(crate) struct BindingPatchLog {
    patches: Vec<BindingPatch>,
    index: BTreeMap<(TreeKey, NodeRef, BindingPart), usize>,
}

#[cfg(not(test))]
pub(crate) struct BindingPatchLog;

#[cfg(not(test))]
impl BindingPatchLog {
    #[inline(always)]
    pub(crate) const fn new() -> Self {
        Self
    }

    #[inline(always)]
    pub(crate) fn mark(&self) -> BindingPatchMark {
        BindingPatchMark()
    }

    #[inline(always)]
    pub(crate) fn rollback(&mut self, _mark: BindingPatchMark) {}

    #[inline(always)]
    pub(crate) fn remove_node(&mut self, _tree: TreeKey, _node: NodeRef) {}

    #[inline(always)]
    pub(crate) fn record<T: BindingValue>(
        &mut self,
        _tree: TreeKey,
        _node: NodeRef,
        _part: BindingPart,
        _old: Option<T>,
        _new: Option<T>,
        _fault: Option<ReadFault>,
    ) {
    }

    #[inline(always)]
    pub(crate) fn clear(&mut self) {}
}

#[cfg(test)]
impl BindingPatchLog {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn clear(&mut self) {
        self.index.clear();
        self.patches.clear();
    }
    /// 记录当前日志位置；只有拟议结构预刷新会产生需要回滚的补丁。
    pub(crate) fn mark(&self) -> BindingPatchMark {
        BindingPatchMark(self.patches.len())
    }

    /// 丢弃标记之后记录的所有补丁（拟议分支被拒绝或释放），并重建去重索引。
    pub(crate) fn rollback(&mut self, mark: BindingPatchMark) {
        if mark.0 >= self.patches.len() {
            return;
        }
        self.patches.truncate(mark.0);
        self.index = self
            .patches
            .iter()
            .enumerate()
            .map(|(index, patch)| ((patch.tree, patch.node, patch.part), index))
            .collect();
    }

    /// 节点释放时丢弃它在本 turn 的补丁；turn 日志只保留仍挂载的节点。
    pub(crate) fn remove_node(&mut self, tree: TreeKey, node: NodeRef) {
        if self.patches.is_empty() {
            return;
        }
        let before = self.patches.len();
        self.patches
            .retain(|patch| patch.tree != tree || patch.node != node);
        if self.patches.len() != before {
            self.index = self
                .patches
                .iter()
                .enumerate()
                .map(|(index, patch)| ((patch.tree, patch.node, patch.part), index))
                .collect();
        }
    }

    /// 记录一次已提交变化；同一 part 一个 turn 内最多保留一条净记录。
    pub(crate) fn record<T: BindingValue>(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: BindingPart,
        old: Option<T>,
        new: Option<T>,
        fault: Option<ReadFault>,
    ) {
        let key = (tree, node, part);
        if let Some(&index) = self.index.get(&key) {
            let net_zero = match (self.patches[index].old.as_ref(), new.as_ref()) {
                (Some(stored), Some(value)) => stored
                    .downcast_ref::<T>()
                    .is_some_and(|stored| stored == value),
                _ => false,
            };
            if net_zero {
                self.remove(index);
                return;
            }
            let patch = &mut self.patches[index];
            patch.new = new.map(|value| Box::new(value) as Box<dyn Any>);
            patch.fault = fault;
            return;
        }
        let index = self.patches.len();
        self.patches.push(BindingPatch {
            tree,
            node,
            part,
            old: old.map(|value| Box::new(value) as Box<dyn Any>),
            new: new.map(|value| Box::new(value) as Box<dyn Any>),
            fault,
        });
        self.index.insert(key, index);
    }

    fn remove(&mut self, index: usize) {
        let removed = self.patches.swap_remove(index);
        self.index
            .remove(&(removed.tree, removed.node, removed.part));
        if let Some(moved) = self.patches.get(index) {
            // swap_remove 把末项移到 index；索引表必须跟随。
            self.index
                .insert((moved.tree, moved.node, moved.part), index);
        }
    }

    /// 取走本 turn 的补丁；结构 part 先于值 part，同一节点按 part 稳定序。
    pub(crate) fn take(&mut self) -> Vec<BindingPatch> {
        self.index.clear();
        let mut patches = std::mem::take(&mut self.patches);
        patches.sort_by(|left, right| {
            (left.part.rank(), left.tree, left.node, left.part).cmp(&(
                right.part.rank(),
                right.tree,
                right.node,
                right.part,
            ))
        });
        patches
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.patches.len()
    }

    #[cfg(test)]
    pub(crate) fn parts(&self) -> Vec<(TreeKey, NodeRef, BindingPart)> {
        self.patches
            .iter()
            .map(|patch| (patch.tree, patch.node, patch.part))
            .collect()
    }
}

/// 绑定消费者的打包引用；`State::consumers` 把来源 DepKey 映射到它们。
///
/// 固定 16 B：NodeRef 8 B + PartId 2 B + kind/padding。
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct ConsumerRef {
    node: NodeRef,
    part: u16,
    kind: ConsumerKind,
}

impl ConsumerRef {
    pub(crate) const fn new(node: NodeRef, part: u16, kind: ConsumerKind) -> Self {
        Self { node, part, kind }
    }

    pub(crate) const fn node(self) -> NodeRef {
        self.node
    }

    pub(crate) const fn kind(self) -> ConsumerKind {
        self.kind
    }
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum ConsumerKind {
    /// 值绑定：文本/属性/样式。
    Binding = 0,
    /// 结构触发：`Show::when` 与 `For` 的行集来源。
    Structural = 1,
    /// 文本输入的 `value` 绑定：相等写入也要重新观察以结算本地编辑。
    Editor = 2,
}

const _: () = assert!(std::mem::size_of::<ConsumerRef>() == 16);

/// 挂载期把公开读源转成绑定槽。
///
/// `Static`/`Once` 的值在这里写入绑定槽的当前值，之后不再求值；动态源只
/// 保存带 generation 的来源描述。静态值没有依赖，也不注册 `DepKey`。
pub(crate) fn read_into_binding<T: BindingValue>(
    read: Read<T>,
    table: &mut BindingTable,
) -> BindingRef {
    match read {
        Read::Static(value) => table.insert::<T>(ReadSlot::Static, Some(value), None),
        Read::Once(value) => {
            let origin = table.once_origin();
            table.insert::<T>(ReadSlot::Once(origin), Some(value.into_inner()), None)
        }
        Read::Dynamic(source) => match source.identity() {
            ReadIdentity::Signal(source) => table.insert::<T>(ReadSlot::Signal(source), None, None),
            ReadIdentity::Memo(source) => table.insert::<T>(ReadSlot::Memo(source), None, None),
            ReadIdentity::Field(key) => table.insert::<T>(ReadSlot::Field(key), None, None),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_presentation::PresentationKey;

    #[test]
    fn fixed_layouts_match_the_arena_contract() {
        assert_eq!(std::mem::size_of::<NodeSlot>(), 64);
        assert!(std::mem::size_of::<ElementData>() <= 96);
        assert_eq!(std::mem::size_of::<ConsumerRef>(), 16);
        assert_eq!(std::mem::size_of::<Option<NodeRef>>(), 8);
        assert_eq!(std::mem::size_of::<PresentationKey>(), 8);
        assert_eq!(std::mem::size_of::<crate::signal::MemoCell>(), 48);
    }

    /// 与 [`BindingSlot`] 相同的字段，去掉跳过求值的源代数。
    // 字段只用于布局对照，测试不读取它们。
    #[allow(dead_code)]
    #[derive(Clone)]
    struct SlotWithoutEpoch<T> {
        source: ReadSlot,
        current: Option<T>,
        fault: Option<ReadFault>,
        generation: u32,
    }

    #[test]
    fn binding_slots_record_the_accepted_skip_evaluation_budget() {
        // 跳过求值的源代数固定多占 8 B；不同值类型下都不触发额外的
        // 对齐填充，说明它是唯一的有意增量。
        fn delta<T>() -> usize {
            std::mem::size_of::<BindingSlot<T>>() - std::mem::size_of::<SlotWithoutEpoch<T>>()
        }
        assert_eq!(std::mem::size_of::<BindingSlot<()>>(), 72);
        assert_eq!(delta::<()>(), 8);
        assert_eq!(delta::<bool>(), 8);
        assert_eq!(delta::<f32>(), 8);
        assert_eq!(delta::<String>(), 8);
    }

    #[test]
    fn binding_refs_round_trip_and_reject_stale_generations() {
        let reference = BindingRef::new(TEXT_TABLE, 7, 3).expect("encodable");
        assert_eq!(reference.table(), TEXT_TABLE);
        assert_eq!(reference.slot(), 7);
        assert_eq!(reference.generation(), 3);
        assert_eq!(BindingRef::from_raw(reference.raw()), reference);
        assert!(BindingRef::new(TEXT_TABLE, 7, 0).is_none());
        assert!(BindingRef::new(TEXT_TABLE, 1 << 24, 1).is_none());
        assert_eq!(std::mem::size_of::<(PartId, BindingRef)>(), 16);
    }

    #[test]
    fn a_released_binding_slot_rejects_the_old_reference() {
        let mut table = BindingTable::new();
        let reference = table.insert::<String>(ReadSlot::Static, Some(String::from("first")), None);
        assert_eq!(
            table
                .slot::<String>(reference)
                .and_then(|slot| slot.current.clone()),
            Some(String::from("first"))
        );
        assert!(table.release(reference));
        assert!(table.slot::<String>(reference).is_none());
        assert!(!table.release(reference));

        let reused = table.insert::<String>(ReadSlot::Static, Some(String::from("second")), None);
        assert_eq!(reused.slot(), reference.slot());
        assert_ne!(reused.generation(), reference.generation());
        assert!(table.slot::<String>(reference).is_none());
        assert_eq!(
            table
                .slot::<String>(reused)
                .and_then(|slot| slot.current.clone()),
            Some(String::from("second"))
        );
        assert_eq!(table.live(), 1);
        assert!(table.release(reused));
        assert_eq!(table.live(), 0);
    }

    #[test]
    fn binding_parts_register_once_and_sort_structure_first() {
        let mut table = BindingTable::new();
        let when = table.part_id(BindingPart::ShowWhen);
        let text = table.part_id(BindingPart::Text);
        let attr = table.part_id(BindingPart::Attr("label"));
        assert_eq!(table.part_id(BindingPart::ShowWhen), when);
        assert_eq!(table.part_id(BindingPart::Text), text);
        assert_eq!(table.part(when), Some(BindingPart::ShowWhen));
        assert!(when < text);
        assert!(text < attr);

        let mut list = BindingList::default();
        assert!(
            list.insert(text, BindingRef::new(TEXT_TABLE, 0, 1).expect("ref"))
                .is_none()
        );
        assert!(
            list.insert(when, BindingRef::new(BOOL_TABLE, 0, 1).expect("ref"))
                .is_none()
        );
        let parts: Vec<PartId> = list.iter().map(|(part, _)| part).collect();
        assert_eq!(parts, vec![when, text]);
        assert_eq!(std::mem::size_of::<(PartId, BindingRef)>(), 16);
    }

    #[test]
    fn binding_types_stay_in_their_typed_tables() {
        let mut table = BindingTable::new();
        let text = table.insert::<String>(ReadSlot::Static, None, None);
        let flag = table.insert::<bool>(ReadSlot::Static, Some(true), None);
        assert!(table.slot::<bool>(text).is_none());
        assert!(table.slot::<String>(flag).is_none());
        assert!(table.slot::<bool>(flag).is_some());
        assert!(table.release(text));
        assert!(table.release(flag));
    }

    #[test]
    fn binding_patches_dedupe_by_node_part_and_apply_structure_first() {
        let tree = TreeKey::from_raw(3);
        let node = NodeRef::new(1, 1).expect("node ref");
        let mut log = BindingPatchLog::default();
        log.record(
            tree,
            node,
            BindingPart::Text,
            Some(String::from("a")),
            Some(String::from("b")),
            None,
        );
        log.record(
            tree,
            node,
            BindingPart::ShowWhen,
            Some(false),
            Some(true),
            None,
        );
        assert_eq!(log.len(), 2);
        // 同一 part 的第二次变化只更新最终值，保留首次 old。
        log.record(
            tree,
            node,
            BindingPart::Text,
            Some(String::from("b")),
            Some(String::from("c")),
            None,
        );
        assert_eq!(log.len(), 2);

        let patches = log.take();
        assert!(log.parts().is_empty(), "taking the log empties it");
        assert_eq!(patches.len(), 2);
        assert_eq!(patches[0].part, BindingPart::ShowWhen);
        assert_eq!(patches[1].part, BindingPart::Text);
        let old = patches[1]
            .old
            .as_ref()
            .and_then(|value| value.downcast_ref::<String>())
            .map(String::as_str);
        let new = patches[1]
            .new
            .as_ref()
            .and_then(|value| value.downcast_ref::<String>())
            .map(String::as_str);
        assert_eq!(old, Some("a"));
        assert_eq!(new, Some("c"));
    }

    #[test]
    fn a_patch_that_returns_to_its_first_value_is_dropped() {
        let tree = TreeKey::from_raw(4);
        let node = NodeRef::new(2, 1).expect("node ref");
        let mut log = BindingPatchLog::default();
        log.record(
            tree,
            node,
            BindingPart::Text,
            Some(String::from("a")),
            Some(String::from("b")),
            None,
        );
        log.record(
            tree,
            node,
            BindingPart::Text,
            Some(String::from("b")),
            Some(String::from("a")),
            None,
        );
        assert_eq!(log.len(), 0, "the net change over the turn is zero");
        assert!(log.take().is_empty());
    }

    #[test]
    fn removing_a_released_node_drops_its_patches_and_rebuilds_the_index() {
        let tree = TreeKey::from_raw(5);
        let released = NodeRef::new(2, 1).expect("node ref");
        let live = NodeRef::new(3, 1).expect("node ref");
        let mut log = BindingPatchLog::default();
        log.record(
            tree,
            released,
            BindingPart::Text,
            Some(String::from("a")),
            Some(String::from("b")),
            None,
        );
        log.record(
            tree,
            released,
            BindingPart::ShowWhen,
            Some(false),
            Some(true),
            None,
        );
        log.record(
            tree,
            live,
            BindingPart::Text,
            Some(String::from("x")),
            Some(String::from("y")),
            None,
        );

        log.remove_node(tree, released);
        assert_eq!(
            log.parts(),
            vec![(tree, live, BindingPart::Text)],
            "only the live node's patch remains"
        );
        // 索引已重建：再次记录同一节点会新增一条记录，而不是命中旧位置。
        log.record(
            tree,
            released,
            BindingPart::Text,
            None,
            Some(String::from("c")),
            None,
        );
        assert_eq!(log.len(), 2);
    }

    #[test]
    fn a_recycled_slot_rejects_the_old_generation() {
        let mut arena = SlotArena::new();
        let tree = TreeKey::from_raw(0);
        let first = arena
            .insert(NodeKindTag::Text, NO_PAYLOAD, tree, None)
            .expect("insert");
        arena.release(first);
        assert!(matches!(
            arena.get(first),
            Err(NodeError::StaleGeneration { .. })
        ));

        let second = arena
            .insert(NodeKindTag::Text, NO_PAYLOAD, tree, None)
            .expect("insert");
        assert_eq!(first.slot(), second.slot());
        assert_ne!(first.generation(), second.generation());
        assert!(matches!(
            arena.get(first),
            Err(NodeError::StaleGeneration { .. })
        ));
        assert!(arena.get(second).is_ok());
        assert!(arena.require_kind(second, NodeKindTag::Element).is_err());
        assert!(arena.require_kind(second, NodeKindTag::Text).is_ok());
    }

    #[test]
    fn parent_and_sibling_links_are_maintained() {
        let mut arena = SlotArena::new();
        let tree = TreeKey::from_raw(0);
        let parent = arena
            .insert(NodeKindTag::Element, 0, tree, None)
            .expect("parent");
        let first = arena
            .insert(NodeKindTag::Text, NO_PAYLOAD, tree, Some(parent))
            .expect("first");
        let second = arena
            .insert(NodeKindTag::Text, NO_PAYLOAD, tree, Some(parent))
            .expect("second");

        let parent_slot = arena.get(parent).expect("parent");
        assert_eq!(parent_slot.first_child, Some(first));
        assert_eq!(parent_slot.last_child, Some(second));
        assert_eq!(arena.get(first).expect("first").next_sibling, Some(second));
        assert_eq!(arena.get(second).expect("second").prev_sibling, Some(first));

        arena.release(first);
        let parent_slot = arena.get(parent).expect("parent");
        assert_eq!(parent_slot.first_child, Some(second));
        assert_eq!(arena.get(second).expect("second").prev_sibling, None);
    }

    #[test]
    fn payload_pool_recycles_a_slot_without_reusing_a_live_handle() {
        let mut pool = Pool::new();
        let first = pool.reserve(String::from("first"));
        assert_eq!(pool.get(first).map(String::as_str), Some("first"));
        assert_eq!(pool.release(first).as_deref(), Some("first"));
        assert!(pool.get(first).is_none());
        assert_eq!(pool.live(), 0);

        let second = pool.reserve(String::from("second"));
        assert_eq!(first, second, "the payload slot is reused");
        assert_eq!(pool.get(second).map(String::as_str), Some("second"));
        assert_eq!(pool.storage_len(), 1);
    }
}
