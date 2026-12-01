//! runtime 与 renderer 之间的呈现输出契约（Tier 2）。
//!
//! 这里定义 runtime 发布、renderer 与宿主消费的全部数据类型：快照、增量、
//! 更新、节点身份、语义投影与行带元数据。本 crate 只依赖 `zenui-style` 的
//! 类型化声明，不依赖 runtime、view、render 或 facade，也不携带几何、闭包与
//! 运行时状态。`zenui` facade 与 `zenui-render` 共享同一份定义，快照→场景→
//! 表面的单向管线因此只有一个权威数据结构。
//!
//! 不变量：`NodeRef` 是唯一身份编码，`PresentationKey` 是它的公开投影；字段
//! 私有，构造与读取只经本 crate 的窄接口，doc-hidden 构造面不经 facade 导出。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::num::NonZeroU64;
use std::sync::Arc;

use zenui_style::{Length, StyleDeclaration};

/// 内部节点身份：32-bit slot + 32-bit generation，0 保留给 `Option`。
///
/// runtime 的 arena 与快照契约共用这一编码：`NodeId` 携带 runtime 与
/// `NodeRef`，`PresentationKey` 是它的 opaque 投影。generation 从 1 开始；
/// 槽位复用会推进 generation，旧引用解析失败。字段保持私有，构造与读取
/// 只经过本 crate 提供的窄接口。
#[doc(hidden)]
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeRef(NonZeroU64);

#[doc(hidden)]
impl NodeRef {
    /// 由槽位与 generation 构造；generation 为 0 时返回 `None`。
    pub fn new(slot: u32, generation: u32) -> Option<Self> {
        if generation == 0 {
            return None;
        }
        NonZeroU64::new((u64::from(slot) << 32) | u64::from(generation)).map(Self)
    }

    /// arena 槽位。
    pub const fn slot(self) -> u32 {
        (self.0.get() >> 32) as u32
    }

    /// 槽位当前的 generation。
    pub const fn generation(self) -> u32 {
        self.0.get() as u32
    }

    /// 编码后的 64 位值；`PresentationKey` 直接使用它。
    pub const fn raw(self) -> u64 {
        self.0.get()
    }

    /// 从编码恢复；只用于编码往返测试。
    #[cfg(test)]
    pub const fn from_raw(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(value) if value.get() as u32 != 0 => Some(Self(value)),
            _ => None,
        }
    }
}

impl fmt::Debug for NodeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeRef({}:{})", self.slot(), self.generation())
    }
}

/// 公开、opaque 的呈现节点身份；所有快照节点（包括文本）都携带它。
///
/// 由 `NodeRef` 编码；槽位复用会换 generation，因此 renderer 的缓存键
/// 不会命中旧节点。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PresentationKey(u64);

impl PresentationKey {
    /// runtime 专用：从内部节点身份投影编码。
    #[doc(hidden)]
    pub const fn from_node(node: NodeRef) -> Self {
        Self(node.raw())
    }

    /// 用于诊断的稳定数值；不承诺对应内部槽位布局。
    pub const fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for PresentationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PresentationKey").field(&self.0).finish()
    }
}

const _: () = assert!(std::mem::size_of::<Option<NodeRef>>() == 8);
const _: () = assert!(std::mem::size_of::<PresentationKey>() == 8);

/// Presentation snapshot 中一个已提交元素的稳定身份。
///
/// Runtime 身份 + arena 槽位 + generation 共同构成身份；槽位复用会推进
/// generation，因此重新挂载得到的不会是旧身份。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId {
    runtime: u32,
    node: NodeRef,
}

const _: () = assert!(std::mem::size_of::<NodeId>() == 16);

impl NodeId {
    /// runtime 专用：由 runtime 标识与内部节点身份构造。
    #[doc(hidden)]
    pub const fn mint(runtime: u32, node: NodeRef) -> Self {
        Self { runtime, node }
    }

    /// runtime 专用：取回构成身份的内部节点编码。
    #[doc(hidden)]
    pub const fn node(self) -> NodeRef {
        self.node
    }

    /// 呈现层使用的公开 key；文本等非元素节点只有 key，没有 `NodeId`。
    pub const fn presentation_key(self) -> PresentationKey {
        PresentationKey::from_node(self.node)
    }

    /// 该 ID 所属的 runtime 标识。
    pub const fn runtime_id(self) -> u32 {
        self.runtime
    }

    /// runtime 专用：arena 槽位，用于诊断与行带换算。
    #[doc(hidden)]
    pub const fn slot(self) -> u32 {
        self.node.slot()
    }

    /// runtime 专用：编辑器按挂载代际区分新旧输入目标。
    #[doc(hidden)]
    pub const fn generation(self) -> u64 {
        self.node.generation() as u64
    }
}

impl fmt::Debug for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NodeId({})", self.slot())
    }
}

/// 一个 Node ID 相对当前已提交界面的状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeStatus {
    /// 该 ID 对应一个已提交元素。
    Live,
    /// 本 Runtime 分配过该 ID，但元素已不在已提交界面中。
    Stale,
    /// 本 Runtime 从未分配过该 ID。
    Unknown,
}

/// 应用外观；影响语义颜色调色板与 `dark:` 条件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Appearance {
    /// 浅色外观。
    #[default]
    Light,
    /// 深色外观。
    Dark,
}

/// 一棵已提交树的呈现数据根；只在 crate 内可见，对外由
/// [`PresentationSnapshot`] 发布。
///
/// `revision` 是构建快照时该树的 revision。树提交了新的有效变化会分配新
/// revision，旧根不再匹配；没有变化时重复读取共享同一个 `Arc`，旧根在最后
/// 一个引用释放后回收。
#[derive(Debug)]
pub(crate) struct SnapshotRoot {
    pub(crate) roots: Vec<SnapshotNode>,
    pub(crate) focus: Option<NodeId>,
    pub(crate) appearance: Appearance,
    pub(crate) row_bands: Vec<SnapshotRowBand>,
    pub(crate) revision: u64,
}

/// 内容等价；版本语义由 [`PresentationSnapshot`] 的相等性负责。
impl PartialEq for SnapshotRoot {
    fn eq(&self, other: &Self) -> bool {
        self.roots == other.roots
            && self.focus == other.focus
            && self.appearance == other.appearance
            && self.row_bands == other.row_bands
    }
}

impl Eq for SnapshotRoot {}

/// 从已提交界面生成的不可变呈现单位；同一 revision 的快照共享一个数据根。
///
/// 这是唯一对外发布的呈现单位；内部数据根 `SnapshotRoot` 不通过公开 API
/// 暴露。`Clone` 只增加 `Arc` 引用计数。相等性先走 `Arc::ptr_eq` 快路径，
/// 再比较 revision；只有 revision 相同而根不同时才深入比较内容。
#[derive(Clone, Debug)]
pub struct PresentationSnapshot {
    pub(crate) root: Arc<SnapshotRoot>,
}

/// 一个窗口化 `For` 的行带元数据；宿主据此把滚动偏移换算成行窗口。
///
/// `top` 是行带起点处的 spacer 元素，`first_row` 是当前已挂载的起始行，
/// `total_rows` 是完整行数。行高是已声明的外层行槽高度；几何在场景构建
/// 时才解析成逻辑点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotRowBand {
    pub(crate) key: u64,
    pub(crate) top: NodeId,
    pub(crate) row_height: Length,
    pub(crate) first_row: usize,
    pub(crate) total_rows: usize,
}

impl SnapshotRowBand {
    /// runtime 专用：构建已提交行带的元数据。
    #[doc(hidden)]
    pub const fn new(
        key: u64,
        top: NodeId,
        row_height: Length,
        first_row: usize,
        total_rows: usize,
    ) -> Self {
        Self {
            key,
            top,
            row_height,
            first_row,
            total_rows,
        }
    }

    /// 跨快照稳定的行带键；只对产生它的 `For` 有效。
    pub const fn key(self) -> u64 {
        self.key
    }

    /// 行带内容起点处的 spacer 元素。
    pub const fn top(self) -> NodeId {
        self.top
    }

    /// 声明的统一行槽高度。
    pub const fn row_height(self) -> Length {
        self.row_height
    }

    /// 当前已挂载的起始行。
    pub const fn first_row(self) -> usize {
        self.first_row
    }

    /// 完整行数；与当前挂载窗口无关。
    pub const fn total_rows(self) -> usize {
        self.total_rows
    }
}

impl PresentationSnapshot {
    /// runtime 专用：发布一次已提交树的完整呈现数据。
    #[doc(hidden)]
    pub fn new(
        roots: Vec<SnapshotNode>,
        focus: Option<NodeId>,
        appearance: Appearance,
        row_bands: Vec<SnapshotRowBand>,
        revision: u64,
    ) -> Self {
        Self {
            root: Arc::new(SnapshotRoot {
                roots,
                focus,
                appearance,
                row_bands,
                revision,
            }),
        }
    }

    /// 构建本快照的树 revision；树提交有效变化后推进。
    pub fn revision(&self) -> u64 {
        self.root.revision
    }

    /// 已提交的应用外观。
    pub fn appearance(&self) -> Appearance {
        self.root.appearance
    }

    /// 已提交的根节点，保持挂载顺序。
    pub fn roots(&self) -> &[SnapshotNode] {
        &self.root.roots
    }

    /// 根内全部呈现节点数，包含元素与文本；O(节点数)。
    ///
    /// 性能门禁用它区分“重建一个快照根”和“重建了更多节点”。
    pub fn node_count(&self) -> usize {
        fn count(node: &SnapshotNode) -> usize {
            match node {
                SnapshotNode::Element(element) => 1 + element.children().map(count).sum::<usize>(),
                SnapshotNode::Text(_) => 1,
            }
        }
        self.root.roots.iter().map(count).sum()
    }

    /// 当前焦点元素；没有可聚焦的已提交目标时为 `None`。
    pub fn focus(&self) -> Option<NodeId> {
        self.root.focus
    }

    /// 窗口化 `For` 的行带，保持挂载顺序；没有窗口化 `For` 时为空。
    pub fn row_bands(&self) -> &[SnapshotRowBand] {
        &self.root.row_bands
    }

    /// 先序遍历全部已提交元素。
    pub fn elements(&self) -> impl Iterator<Item = &SnapshotElement> {
        ElementsIter {
            roots: self.root.roots.iter(),
            stack: Vec::new(),
        }
    }

    /// 按 Node ID 查找已提交元素。
    pub fn node(&self, id: NodeId) -> Option<&SnapshotElement> {
        self.elements().find(|element| element.id() == id)
    }

    /// 按 `aria:label` 查找已提交元素。
    pub fn find_label(&self, label: &str) -> Option<&SnapshotElement> {
        self.elements()
            .find(|element| element.label() == Some(label))
    }
}

impl PartialEq for PresentationSnapshot {
    fn eq(&self, other: &Self) -> bool {
        // 同一个已发布根的快照直接相等；内容没变时运行时复用同一个 Arc。
        if Arc::ptr_eq(&self.root, &other.root) {
            return true;
        }
        // revision 是全局分配、跨树不撞号的值：不同 revision 的已提交状态
        // 不可能等价，不必深比较。
        if self.root.revision != other.root.revision {
            return false;
        }
        // 相同 revision 但不同根只可能来自防御性构造；退化为内容比较，
        // 保持相等关系的自反与传递语义。
        self.root == other.root
    }
}

impl Eq for PresentationSnapshot {}

/// 一次提交相对上次成功发布的呈现变化。
///
/// delta 只携带呈现键，不携带旧值或父链；renderer 用它失效缓存，再从最新
/// 快照根读取节点。`from_revision` 是上次成功发布的 revision，`to_revision`
/// 与携带它的 [`PresentationUpdate`] 的快照 revision 相同。UIA 不消费 delta。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentationDelta {
    from_revision: u64,
    to_revision: u64,
    changed: Vec<PresentationKey>,
    inserted: Vec<PresentationKey>,
    removed: Vec<PresentationKey>,
    removed_subtrees: Vec<PresentationKey>,
    layout_roots: Vec<PresentationKey>,
    focus_changed: bool,
    appearance_changed: bool,
    row_bands_changed: bool,
}

impl PresentationDelta {
    /// 上次成功发布的 revision；宿主跳帧或批量提交时它可能早于 `to - 1`。
    pub const fn from_revision(&self) -> u64 {
        self.from_revision
    }

    /// 本 delta 对应的快照 revision。
    pub const fn to_revision(&self) -> u64 {
        self.to_revision
    }

    /// 属性、文本或直接子序变化的节点，包含这些变化的所有祖先路径。
    pub fn changed(&self) -> &[PresentationKey] {
        &self.changed
    }

    /// 新子树里的每个节点。
    pub fn inserted(&self) -> &[PresentationKey] {
        &self.inserted
    }

    /// 被移除子树里的每个节点。
    pub fn removed(&self) -> &[PresentationKey] {
        &self.removed
    }

    /// 被移除子树的根；renderer 可据此快速丢弃整棵缓存。
    pub fn removed_subtrees(&self) -> &[PresentationKey] {
        &self.removed_subtrees
    }

    /// 需要重新布局的最高变化节点；祖先不再重复出现。
    pub fn layout_roots(&self) -> &[PresentationKey] {
        &self.layout_roots
    }

    /// 本次 delta 是否改变焦点。
    pub const fn focus_changed(&self) -> bool {
        self.focus_changed
    }

    /// 本次 delta 是否改变应用外观。
    pub const fn appearance_changed(&self) -> bool {
        self.appearance_changed
    }

    /// 本次 delta 是否改变窗口化行带。
    pub const fn row_bands_changed(&self) -> bool {
        self.row_bands_changed
    }

    /// runtime 专用：由路径复制构建记录装配 delta。
    ///
    /// 集合保持稳定顺序（升序 key），构建器只记录键，不复制旧值或父链。
    /// 调用方只在能安全累计时调用：顶层根 key 序列变化或不完整变更集必须
    /// 发布完整根，而不是一个漏项的 delta。
    #[doc(hidden)]
    #[expect(clippy::too_many_arguments)]
    pub fn from_build(
        from_revision: u64,
        to_revision: u64,
        changed: Vec<PresentationKey>,
        inserted: Vec<PresentationKey>,
        removed: Vec<PresentationKey>,
        removed_subtrees: Vec<PresentationKey>,
        layout_roots: Vec<PresentationKey>,
        focus_changed: bool,
        appearance_changed: bool,
        row_bands_changed: bool,
    ) -> Self {
        Self {
            from_revision,
            to_revision,
            changed,
            inserted,
            removed,
            removed_subtrees,
            layout_roots,
            focus_changed,
            appearance_changed,
            row_bands_changed,
        }
    }

    /// 计算两棵已发布根之间的累计变化；revision 相同则没有新 delta。
    ///
    /// 这是等价性测试使用的全量参考实现；runtime 的发布路径改用构建记录。
    #[doc(hidden)]
    pub fn between(
        previous: &PresentationSnapshot,
        current: &PresentationSnapshot,
    ) -> Option<Self> {
        if previous.revision() == current.revision() {
            return None;
        }
        // 顶层根列表没有呈现键：插入、移除或重排会改变绘制与命中顺序，
        // 但没有任何父节点可以标记。发布完整根，而不是一个漏掉顺序的 delta。
        let old_roots: Vec<PresentationKey> =
            previous.roots().iter().map(SnapshotNode::key).collect();
        let new_roots: Vec<PresentationKey> =
            current.roots().iter().map(SnapshotNode::key).collect();
        if old_roots != new_roots {
            return None;
        }
        let old = SnapshotIndex::new(previous);
        let new = SnapshotIndex::new(current);

        let mut inserted_keys = BTreeSet::new();
        for key in new.nodes.keys() {
            if !old.nodes.contains_key(key) {
                inserted_keys.insert(*key);
            }
        }
        let mut removed_keys = BTreeSet::new();
        for key in old.nodes.keys() {
            if !new.nodes.contains_key(key) {
                removed_keys.insert(*key);
            }
        }
        let removed_subtrees: Vec<PresentationKey> = removed_keys
            .iter()
            .copied()
            .filter(|key| {
                old.parent(*key)
                    .is_none_or(|parent| !removed_keys.contains(&parent))
            })
            .collect();

        let mut changed = BTreeSet::new();
        for (key, old_node) in &old.nodes {
            let Some(new_node) = new.nodes.get(key) else {
                continue;
            };
            if shallow_changed(old_node, new_node) || old.child_keys(*key) != new.child_keys(*key) {
                changed.insert(*key);
            }
        }
        // 结构或文本变化沿祖先链上传：renderer 只需按 key 失效路径。
        let mut ancestors = changed.iter().copied().collect::<Vec<_>>();
        while let Some(key) = ancestors.pop() {
            let mut parent = new.parent(key);
            while let Some(key) = parent {
                if !changed.insert(key) {
                    break;
                }
                ancestors.push(key);
                parent = new.parent(key);
            }
        }

        let mut layout = changed.clone();
        for key in &inserted_keys {
            if new
                .parent(*key)
                .is_none_or(|parent| !inserted_keys.contains(&parent))
            {
                layout.insert(*key);
            }
        }
        layout.extend(removed_subtrees.iter().copied());
        let layout_roots: Vec<PresentationKey> = layout
            .iter()
            .copied()
            .filter(|key| {
                let mut parent = parent_of(&old, &new, *key);
                while let Some(key) = parent {
                    if layout.contains(&key) {
                        return false;
                    }
                    parent = parent_of(&old, &new, key);
                }
                true
            })
            .collect();

        Some(Self {
            from_revision: previous.revision(),
            to_revision: current.revision(),
            changed: changed.into_iter().collect(),
            inserted: inserted_keys.into_iter().collect(),
            removed: removed_keys.into_iter().collect(),
            removed_subtrees,
            layout_roots,
            focus_changed: previous.focus() != current.focus(),
            appearance_changed: previous.appearance() != current.appearance(),
            row_bands_changed: previous.row_bands() != current.row_bands(),
        })
    }
}

/// 宿主/renderer 消费的唯一发布单位；`delta: None` 表示完整根。
///
/// 首次发布、隐藏窗口重新显示后的首次发布以及无法安全累计时都发布完整根。
#[derive(Clone, Debug)]
pub struct PresentationUpdate {
    snapshot: PresentationSnapshot,
    delta: Option<PresentationDelta>,
}

impl PresentationUpdate {
    /// runtime 专用：把快照与累计 delta 组装为一次发布。
    #[doc(hidden)]
    pub fn new(snapshot: PresentationSnapshot, delta: Option<PresentationDelta>) -> Self {
        Self { snapshot, delta }
    }

    /// 本次发布的快照。
    pub fn snapshot(&self) -> &PresentationSnapshot {
        &self.snapshot
    }

    /// 相对上次成功发布的累计 delta；`None` 表示必须按根全量重建。
    pub fn delta(&self) -> Option<&PresentationDelta> {
        self.delta.as_ref()
    }

    /// 取出本次发布的快照。
    pub fn into_snapshot(self) -> PresentationSnapshot {
        self.snapshot
    }
}

/// 按呈现键索引的只读快照视图；只用于计算 delta。
struct SnapshotIndex<'a> {
    nodes: BTreeMap<PresentationKey, &'a SnapshotNode>,
    parents: BTreeMap<PresentationKey, Option<PresentationKey>>,
    children: BTreeMap<PresentationKey, Vec<PresentationKey>>,
}

impl<'a> SnapshotIndex<'a> {
    fn new(snapshot: &'a PresentationSnapshot) -> Self {
        let mut index = Self {
            nodes: BTreeMap::new(),
            parents: BTreeMap::new(),
            children: BTreeMap::new(),
        };
        for node in snapshot.roots() {
            index.collect(node, None);
        }
        index
    }

    fn collect(&mut self, node: &'a SnapshotNode, parent: Option<PresentationKey>) {
        let key = node.key();
        self.nodes.insert(key, node);
        self.parents.insert(key, parent);
        if let SnapshotNode::Element(element) = node {
            let children: Vec<PresentationKey> =
                element.children().map(SnapshotNode::key).collect();
            self.children.insert(key, children);
            for child in element.children() {
                self.collect(child, Some(key));
            }
        }
    }

    fn parent(&self, key: PresentationKey) -> Option<PresentationKey> {
        self.parents.get(&key).copied().flatten()
    }

    fn child_keys(&self, key: PresentationKey) -> &[PresentationKey] {
        self.children.get(&key).map_or(&[], Vec::as_slice)
    }
}

fn parent_of(
    old: &SnapshotIndex<'_>,
    new: &SnapshotIndex<'_>,
    key: PresentationKey,
) -> Option<PresentationKey> {
    if new.nodes.contains_key(&key) {
        new.parent(key)
    } else {
        old.parent(key)
    }
}

/// 节点自身的内容是否变化；子节点变化由调用方单独比较。
fn shallow_changed(left: &SnapshotNode, right: &SnapshotNode) -> bool {
    match (left, right) {
        (SnapshotNode::Element(left), SnapshotNode::Element(right)) => {
            left.id() != right.id()
                || left.tag != right.tag
                || left.attrs != right.attrs
                || left.styles != right.styles
                || left.edit != right.edit
                || left.semantics != right.semantics
        }
        (SnapshotNode::Text(left), SnapshotNode::Text(right)) => left.text != right.text,
        _ => true,
    }
}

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
type ChunkList = Arc<[NodeChunk]>;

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
    chunks: Option<ChunkList>,
}

impl SnapshotChildren {
    /// 子节点数。
    pub fn len(&self) -> usize {
        let Some(chunks) = self.chunks.as_deref() else {
            return 0;
        };
        let last = chunks.last().map_or(0, |chunk| chunk.len());
        chunks.len().saturating_sub(1) * CHILD_CHUNK + last
    }

    /// 是否没有子节点。
    pub fn is_empty(&self) -> bool {
        self.chunks.is_none()
    }

    /// 按呈现顺序迭代子节点。
    pub fn iter(&self) -> ChildrenIter<'_> {
        ChildrenIter {
            chunks: self.chunks.as_deref().unwrap_or_default().iter(),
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
                .is_some_and(|chunks| chunks_are_shared(chunks, &nodes))
        {
            return previous.clone();
        }
        let old_chunks = previous.and_then(|previous| previous.chunks.as_deref());
        let mut chunks: Vec<NodeChunk> = Vec::with_capacity(nodes.len().div_ceil(CHILD_CHUNK));
        for (index, window) in nodes.chunks(CHILD_CHUNK).enumerate() {
            match old_chunks.and_then(|chunks| chunks.get(index)) {
                Some(old) if chunk_is_shared(old, window) => {
                    chunks.push(Arc::clone(old));
                }
                _ => chunks.push(Arc::from(window.to_vec())),
            }
        }
        Self {
            chunks: Some(Arc::from(chunks.into_boxed_slice())),
        }
    }

    /// 由独占节点装配序列；每个节点得到自己的共享句柄。
    #[doc(hidden)]
    pub fn from_nodes(nodes: Vec<SnapshotNode>) -> Self {
        let handles = nodes.into_iter().map(Arc::new).collect();
        Self::rebuild(None, handles)
    }

    /// 两个序列是否共享全部块（含外层数组）。
    fn shares_with(&self, other: &Self) -> bool {
        match (self.chunks.as_deref(), other.chunks.as_deref()) {
            (None, None) => true,
            (Some(left), Some(right)) => {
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
struct ElementsIter<'a> {
    roots: std::slice::Iter<'a, SnapshotNode>,
    stack: Vec<ChildrenIter<'a>>,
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

/// 已提交界面中的一个节点：元素或文本，二者都带跨快照稳定的呈现身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotNode {
    /// 一个元素节点。
    Element(SnapshotElement),
    /// 一段文本节点。
    Text(SnapshotText),
}

/// 快照节点的头预算：`SnapshotNode`（元素槽头与文本槽头的联合）必须
/// 落在 64–96 B，元素变体决定实际大小。
///
/// 元素槽头把 `NodeId` 拆成 `NodeRef` 与 runtime 以省下一次对齐填充，
/// attrs/edit/children 全部外置；内联 `TextEditState`（88 B）会立刻
/// 破坏预算，因此编辑状态装箱。
const _: () = assert!(std::mem::size_of::<SnapshotNode>() >= 64);
const _: () = assert!(std::mem::size_of::<SnapshotNode>() <= 96);

impl SnapshotNode {
    /// 若当前节点是元素，返回其元素数据。
    pub fn as_element(&self) -> Option<&SnapshotElement> {
        match self {
            Self::Element(element) => Some(element),
            Self::Text(_) => None,
        }
    }

    /// 若当前节点是文本，返回文本内容。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Element(_) => None,
            Self::Text(text) => Some(text.text()),
        }
    }

    /// 元素节点的公开 ID；文本节点没有 `NodeId`。
    pub fn id(&self) -> Option<NodeId> {
        self.as_element().map(SnapshotElement::id)
    }

    /// 呈现身份；结构节点在快照中透明，元素与文本都直接携带 key。
    pub fn key(&self) -> PresentationKey {
        match self {
            Self::Element(element) => element.key(),
            Self::Text(text) => text.key(),
        }
    }
}

/// 一个已提交的文本节点：呈现身份与已提交文本内容。
///
/// 文本载荷以 `Arc<str>` 共享；文本变化只替换该节点及其祖先路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotText {
    pub(crate) key: PresentationKey,
    pub(crate) text: Arc<str>,
}

impl SnapshotText {
    /// runtime 专用：构建一个已提交文本节点。
    #[doc(hidden)]
    pub fn new(key: PresentationKey, text: String) -> Self {
        Self {
            key,
            text: Arc::from(text),
        }
    }

    /// 跨快照稳定的呈现身份，用作布局与增量缓存键。
    pub const fn key(&self) -> PresentationKey {
        self.key
    }

    /// 已提交文本。
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// 一个已提交元素：稳定身份、tag、呈现属性和已提交子节点顺序。
///
/// 槽头落在 64–96 B 预算内，见 [`SnapshotNode`] 的断言。`NodeId` 由 `NodeRef`
/// 与 runtime 重建；attrs 以 boxed slice 持有，edit 只在文本输入上分配；
/// children 是不可变持久序列，未变化的子序列跨 revision 共享。
#[derive(Clone, PartialEq, Eq)]
pub struct SnapshotElement {
    pub(crate) node: NodeRef,
    pub(crate) runtime: u32,
    pub(crate) tag: &'static str,
    pub(crate) attrs: Box<[SnapshotAttr]>,
    pub(crate) styles: Cow<'static, [StyleDeclaration]>,
    pub(crate) edit: Option<Box<TextEditState>>,
    pub(crate) semantics: SnapshotSemantics,
    pub(crate) children: SnapshotChildren,
}

impl fmt::Debug for SnapshotElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 保持与字段内联 `id: NodeId` 时相同的诊断形状。
        f.debug_struct("SnapshotElement")
            .field("id", &self.id())
            .field("tag", &self.tag)
            .field("attrs", &self.attrs)
            .field("styles", &self.styles)
            .field("edit", &self.edit)
            .field("semantics", &self.semantics)
            .field("children", &self.children)
            .finish()
    }
}

/// runtime 专用：一个元素的完整载荷；先在载荷层比较，再决定是否复用旧节点。
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct SnapshotElementParts {
    node: NodeRef,
    runtime: u32,
    tag: &'static str,
    attrs: Box<[SnapshotAttr]>,
    styles: Cow<'static, [StyleDeclaration]>,
    edit: Option<Box<TextEditState>>,
    semantics: SnapshotSemantics,
}

impl SnapshotElementParts {
    /// runtime 专用：收集一个已提交元素的全部载荷字段。
    #[doc(hidden)]
    pub fn new(
        id: NodeId,
        tag: &'static str,
        attrs: Vec<SnapshotAttr>,
        styles: Cow<'static, [StyleDeclaration]>,
        edit: Option<TextEditState>,
        semantics: SnapshotSemantics,
    ) -> Self {
        Self {
            node: id.node(),
            runtime: id.runtime_id(),
            tag,
            attrs: attrs.into_boxed_slice(),
            styles,
            edit: edit.map(Box::new),
            semantics,
        }
    }

    /// 载荷内容是否与该元素相同。
    #[doc(hidden)]
    pub fn matches(&self, element: &SnapshotElement) -> bool {
        self.node == element.node
            && self.runtime == element.runtime
            && self.tag == element.tag
            && self.attrs == element.attrs
            && self.styles == element.styles
            && self.edit == element.edit
            && self.semantics == element.semantics
    }

    /// runtime 专用：把载荷装配成元素；调用方负责子序列共享。
    #[doc(hidden)]
    pub fn into_element(self, children: SnapshotChildren) -> SnapshotElement {
        SnapshotElement {
            node: self.node,
            runtime: self.runtime,
            tag: self.tag,
            attrs: self.attrs,
            styles: self.styles,
            edit: self.edit,
            semantics: self.semantics,
            children,
        }
    }
}

impl SnapshotElement {
    /// runtime 专用：构建一个已提交元素及其子节点顺序。
    #[doc(hidden)]
    pub fn new(
        id: NodeId,
        tag: &'static str,
        attrs: Vec<SnapshotAttr>,
        styles: Cow<'static, [StyleDeclaration]>,
        edit: Option<TextEditState>,
        semantics: SnapshotSemantics,
        children: Vec<SnapshotNode>,
    ) -> Self {
        Self {
            node: id.node(),
            runtime: id.runtime_id(),
            tag,
            attrs: attrs.into_boxed_slice(),
            styles,
            edit: edit.map(Box::new),
            semantics,
            children: SnapshotChildren::from_nodes(children),
        }
    }

    /// runtime 专用：路径复制装配元素。
    ///
    /// 载荷与子序列都未变化时返回 `None`，调用方继续持有旧节点句柄；
    /// 否则返回新装配的元素。
    #[doc(hidden)]
    pub fn rebuilt(
        previous: &SnapshotElement,
        parts: SnapshotElementParts,
        children: SnapshotChildren,
    ) -> Option<Self> {
        if parts.matches(previous) && children.shares_with(&previous.children) {
            None
        } else {
            Some(parts.into_element(children))
        }
    }

    /// runtime 专用：该元素的公开 ID。
    pub const fn id(&self) -> NodeId {
        NodeId::mint(self.runtime, self.node)
    }

    /// 呈现身份；与 `id.presentation_key()` 相同，便于与文本节点统一处理。
    pub const fn key(&self) -> PresentationKey {
        PresentationKey::from_node(self.node)
    }

    /// 元素的 intrinsic 标签名。
    pub const fn tag(&self) -> &'static str {
        self.tag
    }

    /// 已解析的呈现属性，保持声明顺序。未解析的属性不出现；
    /// checkbox 例外，其 `checked` 始终反映已提交的本地状态。
    pub fn attrs(&self) -> &[SnapshotAttr] {
        &self.attrs
    }

    /// 类型化样式声明：class 声明保持源码顺序，inline 声明附加在其后，
    /// 由 `origin` 区分。原始 `class` 字符串不会出现在属性或这里。
    pub fn styles(&self) -> &[StyleDeclaration] {
        &self.styles
    }

    /// 按名称查找已解析属性。
    pub fn attr(&self, name: &str) -> Option<&SnapshotAttr> {
        self.attrs.iter().find(|attr| attr.name == name)
    }

    /// `value` 属性的文本值。
    pub fn text_value(&self) -> Option<&str> {
        self.attr("value").and_then(SnapshotAttr::as_text)
    }

    /// 已提交 selection 对应的文本；折叠、越界或没有 `value` 时为 `None`。
    ///
    /// 偏移按字符计，不按 UTF-16 code unit 或字节；宿主剪贴板与测试宿主
    /// 共用这一份切片规则。
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.edit.as_deref()?.selection()?;
        if start >= end {
            return None;
        }
        let value = self.text_value()?;
        let selected: String = value.chars().skip(start).take(end - start).collect();
        (!selected.is_empty()).then_some(selected)
    }

    /// `aria:label` 属性的文本值。
    pub fn label(&self) -> Option<&str> {
        self.attr("aria:label").and_then(SnapshotAttr::as_text)
    }

    /// `disabled` 是否为真；缺省属性视为未禁用。
    pub fn disabled(&self) -> bool {
        self.attr("disabled").and_then(SnapshotAttr::as_bool) == Some(true)
    }

    /// `checked` 属性的布尔值。
    pub fn checked(&self) -> Option<bool> {
        self.attr("checked").and_then(SnapshotAttr::as_bool)
    }

    /// `aria:pressed` 是否为真；缺省属性视为未按下。
    pub fn pressed(&self) -> bool {
        self.attr("aria:pressed").and_then(SnapshotAttr::as_bool) == Some(true)
    }

    /// `checked` 或 `aria:pressed` 的布尔状态；两者都缺失时为 `None`。
    ///
    /// 复选框的 `checked` 优先于 `aria:pressed`。UIA Toggle pattern 的存在性
    /// 与切换目标都使用这一个定义。
    pub fn toggle_state(&self) -> Option<bool> {
        self.checked()
            .or_else(|| self.attr("aria:pressed").and_then(SnapshotAttr::as_bool))
    }

    /// 文本输入控件的本地编辑状态；其他元素为 `None`。
    pub fn edit(&self) -> Option<&TextEditState> {
        self.edit.as_deref()
    }

    /// 直接子节点数。
    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// 已提交子节点，按呈现顺序迭代。
    ///
    /// 子节点是持久序列而不是连续切片：未变化的子序列跨 revision 共享，
    /// 消费方按顺序迭代，不能假设内存连续。
    pub fn children(&self) -> impl Iterator<Item = &SnapshotNode> + '_ {
        self.children.iter()
    }

    /// runtime 专用：该元素的子节点持久序列。
    #[doc(hidden)]
    pub fn children_sequence(&self) -> &SnapshotChildren {
        &self.children
    }

    /// 直接文本子节点的顺序拼接。
    pub fn text(&self) -> String {
        let mut text = String::new();
        for child in self.children() {
            if let SnapshotNode::Text(value) = child {
                text.push_str(value.text());
            }
        }
        text
    }

    /// 语义投影：键盘可聚焦性与已挂载的用户动作。
    ///
    /// `focusable` 不考虑 `disabled`，也不表达可见性；未挂载、被过滤或不在
    /// 行窗口内的元素不出现在快照中。消费者把本值与 [`Self::disabled`]
    /// 组合计算实际的可聚焦性。
    pub const fn semantics(&self) -> SnapshotSemantics {
        self.semantics
    }
}

/// 一个已提交元素的语义投影：固有键盘可聚焦性与已挂载的用户动作。
///
/// 这是 UIA 需要的运行时时序投影，不包含平台 provider。`focusable` 只表示
/// 元素的种类或 focus/blur 处理器允许键盘聚焦；`disabled` 与可见性仍是独立
/// 状态，由消费者组合。新增动作扩展 [`SnapshotAction`]，不向
/// [`SnapshotElement`] 逐项添加布尔字段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotSemantics {
    focusable: bool,
    actions: SnapshotActions,
}

impl SnapshotSemantics {
    /// runtime 专用：记录一个元素的固有可聚焦性与已挂载动作。
    #[doc(hidden)]
    pub const fn new(focusable: bool, actions: SnapshotActions) -> Self {
        Self { focusable, actions }
    }

    /// 元素是否具有键盘可聚焦的固有语义，忽略 `disabled` 与可见性。
    pub const fn focusable(&self) -> bool {
        self.focusable
    }

    /// 已挂载的用户动作集合。
    pub const fn actions(&self) -> SnapshotActions {
        self.actions
    }

    /// 指定动作是否有已挂载的处理器。
    pub const fn has_action(&self, action: SnapshotAction) -> bool {
        self.actions.contains(action)
    }
}

/// 快照可能报告的用户动作；新增动作扩展此枚举和 [`SnapshotActions`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotAction {
    /// 点击动作。
    Click,
    /// 值变化动作。
    Change,
    /// 文本输入动作。
    Input,
}

impl SnapshotAction {
    const fn bit(self) -> u8 {
        match self {
            Self::Click => 1 << 0,
            Self::Change => 1 << 1,
            Self::Input => 1 << 2,
        }
    }
}

/// 一个元素上已挂载的用户动作集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotActions(u8);

impl SnapshotActions {
    /// runtime 专用：登记一个已挂载的用户动作。
    #[doc(hidden)]
    pub fn insert(&mut self, action: SnapshotAction) {
        self.0 |= action.bit();
    }

    /// 集合是否为空。
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 指定动作是否在集合中。
    pub const fn contains(self, action: SnapshotAction) -> bool {
        self.0 & action.bit() != 0
    }

    /// 按固定顺序遍历已挂载的动作。
    pub fn iter(self) -> impl Iterator<Item = SnapshotAction> {
        [
            SnapshotAction::Click,
            SnapshotAction::Change,
            SnapshotAction::Input,
        ]
        .into_iter()
        .filter(move |action| self.contains(*action))
    }
}

/// 文本输入控件的本地编辑状态；caret 与 selection 以字符数计。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEditState {
    pub(crate) caret: usize,
    pub(crate) anchor: usize,
    pub(crate) selection: Option<(usize, usize)>,
    pub(crate) preedit: Option<String>,
    pub(crate) composition: Option<(usize, usize)>,
}

impl TextEditState {
    /// runtime 专用：发布文本输入控件某一帧的本地编辑状态。
    #[doc(hidden)]
    pub fn new(
        caret: usize,
        anchor: usize,
        selection: Option<(usize, usize)>,
        preedit: Option<String>,
        composition: Option<(usize, usize)>,
    ) -> Self {
        Self {
            caret,
            anchor,
            selection,
            preedit,
            composition,
        }
    }

    /// 选择的活动端（焦点）；折叠时与 `anchor` 相同。
    pub const fn caret(&self) -> usize {
        self.caret
    }

    /// 选择的活动端（焦点）；折叠时等于 `caret`。Shift 扩展选择时另一端保持不动。
    pub const fn anchor(&self) -> usize {
        self.anchor
    }

    /// 归一化的选择区间，未选择时为 `None`。折叠的 `None` 与
    /// `Some((c, c))` 表示同一位置：`set_caret` 只在实际移动时写入
    /// `(offset, offset)`，等位写入保持已有编码。
    pub const fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    /// 组合中的 preedit 文本；未组合时为 `None`。
    pub fn preedit(&self) -> Option<&str> {
        self.preedit.as_deref()
    }

    /// 组合替换的字符区间（`start..end`，按当前值计）；未组合时为 `None`。
    /// 提交时会用 preedit 替换该区间。
    pub const fn composition(&self) -> Option<(usize, usize)> {
        self.composition
    }
}

/// 一个已解析的呈现属性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotAttr {
    pub(crate) name: &'static str,
    pub(crate) value: SnapshotValue,
}

impl SnapshotAttr {
    /// runtime 专用：构建一个已解析的呈现属性。
    #[doc(hidden)]
    pub fn new(name: &'static str, value: SnapshotValue) -> Self {
        Self { name, value }
    }

    /// runtime 专用：用已提交的本地状态覆盖属性值。
    #[doc(hidden)]
    pub fn set_value(&mut self, value: SnapshotValue) {
        self.value = value;
    }

    /// 属性名。
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// 属性值。
    pub const fn value(&self) -> &SnapshotValue {
        &self.value
    }

    /// 若属性值是文本，返回其内容。
    pub fn as_text(&self) -> Option<&str> {
        self.value.as_text()
    }

    /// 若属性值是布尔，返回其内容。
    pub fn as_bool(&self) -> Option<bool> {
        self.value.as_bool()
    }
}

/// 已解析属性的类型化值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotValue {
    /// 文本值。
    Text(String),
    /// 布尔值。
    Bool(bool),
}

impl SnapshotValue {
    /// 若值是文本，返回其内容。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Bool(_) => None,
        }
    }

    /// 若值是布尔，返回其内容。
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            Self::Text(_) => None,
        }
    }
}

/// 便于人工检查的确定性树形打印；`#n` 是挂载顺序编号，只用于阅读，
/// 不是可用于派发的 Node ID。
impl fmt::Display for PresentationSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.root.focus {
            Some(id) => writeln!(f, "focus=#{}", id.slot())?,
            None => writeln!(f, "focus=-")?,
        }
        for node in &self.root.roots {
            write_node(f, node, 0)?;
        }
        Ok(())
    }
}

fn write_node(f: &mut fmt::Formatter<'_>, node: &SnapshotNode, depth: usize) -> fmt::Result {
    for _ in 0..depth {
        f.write_str("  ")?;
    }
    match node {
        SnapshotNode::Text(text) => writeln!(f, "{:?}", text.text()),
        SnapshotNode::Element(element) => {
            write!(f, "{}#{}", element.tag, element.id().slot())?;
            for attr in &element.attrs {
                match &attr.value {
                    SnapshotValue::Text(text) => write!(f, " {}={text:?}", attr.name)?,
                    SnapshotValue::Bool(value) => write!(f, " {}={value}", attr.name)?,
                }
            }
            if let Some(edit) = &element.edit {
                write!(f, " caret={}", edit.caret)?;
                if let Some((start, end)) = edit.selection {
                    write!(f, " selection={start}..{end}")?;
                }
                if let Some(preedit) = &edit.preedit {
                    write!(f, " preedit={preedit:?}")?;
                }
            }
            writeln!(f)?;
            for child in element.children() {
                write_node(f, child, depth + 1)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::sync::Arc;

    use super::{
        Appearance, NodeId, NodeRef, PresentationKey, PresentationSnapshot, SnapshotAction,
        SnapshotActions, SnapshotAttr, SnapshotChildren, SnapshotElement, SnapshotElementParts,
        SnapshotNode, SnapshotSemantics, SnapshotText, SnapshotValue,
    };

    fn element(semantics: SnapshotSemantics) -> SnapshotElement {
        element_with_attrs(semantics, Vec::new())
    }

    fn element_with_attrs(
        semantics: SnapshotSemantics,
        attrs: Vec<SnapshotAttr>,
    ) -> SnapshotElement {
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
            "view",
            attrs,
            Cow::Borrowed(&[]),
            None,
            semantics,
            Vec::new(),
        )
    }

    fn text_input(value: &str, selection: Option<(usize, usize)>) -> SnapshotElement {
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
            "view",
            vec![SnapshotAttr {
                name: "value",
                value: SnapshotValue::Text(value.to_owned()),
            }],
            Cow::Borrowed(&[]),
            Some(super::TextEditState::new(0, 0, selection, None, None)),
            SnapshotSemantics::default(),
            Vec::new(),
        )
    }

    #[test]
    fn selected_text_slices_by_character_and_rejects_folded_ranges() {
        let element = text_input("a你好🙂z", Some((1, 4)));
        assert_eq!(element.selected_text().as_deref(), Some("你好🙂"));
        assert_eq!(text_input("abc", Some((1, 1))).selected_text(), None);
        assert_eq!(text_input("abc", None).selected_text(), None);
        assert_eq!(text_input("abc", Some((9, 12))).selected_text(), None);
    }

    #[test]
    fn action_sets_compose_and_iterate_in_a_fixed_order() {
        let mut actions = SnapshotActions::default();
        assert!(actions.is_empty());
        actions.insert(SnapshotAction::Input);
        actions.insert(SnapshotAction::Click);
        assert!(!actions.is_empty());
        assert!(actions.contains(SnapshotAction::Click));
        assert!(actions.contains(SnapshotAction::Input));
        assert!(!actions.contains(SnapshotAction::Change));
        assert_eq!(
            actions.iter().collect::<Vec<_>>(),
            vec![SnapshotAction::Click, SnapshotAction::Input]
        );
    }

    #[test]
    fn snapshot_equality_includes_the_semantic_projection() {
        let plain = element(SnapshotSemantics::new(false, SnapshotActions::default()));
        let same = element(SnapshotSemantics::new(false, SnapshotActions::default()));
        let focusable = element(SnapshotSemantics::new(true, SnapshotActions::default()));
        let mut actions = SnapshotActions::default();
        actions.insert(SnapshotAction::Click);
        let clickable = element(SnapshotSemantics::new(true, actions));

        assert_eq!(plain, same, "identical projections stay equal");
        assert_ne!(plain, focusable, "focusability contributes to equality");
        assert_ne!(
            focusable, clickable,
            "mounted actions contribute to equality"
        );
    }

    #[test]
    fn toggle_state_prefers_checked_and_falls_back_to_pressed() {
        let element = element(SnapshotSemantics::default());
        assert_eq!(element.toggle_state(), None);
        let element = element_with_attrs(
            SnapshotSemantics::default(),
            vec![SnapshotAttr {
                name: "aria:pressed",
                value: SnapshotValue::Bool(true),
            }],
        );
        assert_eq!(element.toggle_state(), Some(true));
        let element = element_with_attrs(
            SnapshotSemantics::default(),
            vec![
                SnapshotAttr {
                    name: "aria:pressed",
                    value: SnapshotValue::Bool(true),
                },
                SnapshotAttr {
                    name: "checked",
                    value: SnapshotValue::Bool(false),
                },
            ],
        );
        assert_eq!(
            element.toggle_state(),
            Some(false),
            "checked wins over aria:pressed"
        );
    }

    fn text_node(slot: u32, text: &str) -> SnapshotNode {
        SnapshotNode::Text(SnapshotText::new(
            PresentationKey::from_node(NodeRef::new(slot, 1).expect("test node")),
            text.to_owned(),
        ))
    }

    fn snapshot(revision: u64, text: &str) -> PresentationSnapshot {
        PresentationSnapshot::new(
            vec![text_node(0, text)],
            None,
            Appearance::Light,
            Vec::new(),
            revision,
        )
    }

    #[test]
    fn snapshots_with_the_same_revision_and_content_are_equal() {
        let first = snapshot(7, "same");
        assert_eq!(first, first.clone(), "clones share the published root");
        assert_eq!(
            first,
            snapshot(7, "same"),
            "equal revisions compare content"
        );
    }

    #[test]
    fn a_different_revision_is_not_equal_even_with_equal_content() {
        assert_ne!(
            snapshot(7, "same"),
            snapshot(8, "same"),
            "revision alone decides inequality before any deep comparison"
        );
    }

    #[test]
    fn equal_revisions_still_compare_content_defensively() {
        assert_ne!(
            snapshot(7, "left"),
            snapshot(7, "right"),
            "independent roots at one revision cannot be assumed equal"
        );
    }

    #[test]
    fn snapshot_node_headers_stay_inside_the_layout_budget() {
        let header = std::mem::size_of::<SnapshotNode>();
        assert!(
            (64..=96).contains(&header),
            "snapshot node header must stay within 64–96 B, got {header}"
        );
        assert!(
            std::mem::size_of::<SnapshotElement>() <= header,
            "the element variant defines the header size"
        );
        assert_eq!(std::mem::size_of::<SnapshotText>(), 24);
    }

    #[test]
    fn child_sequences_iterate_in_order_and_count_every_node() {
        let children = vec![
            SnapshotNode::Text(SnapshotText::new(
                PresentationKey::from_node(NodeRef::new(10, 1).expect("node")),
                String::from("left"),
            )),
            SnapshotNode::Element(SnapshotElement::new(
                NodeId::mint(1, NodeRef::new(11, 1).expect("node")),
                "view",
                Vec::new(),
                Cow::Borrowed(&[]),
                None,
                SnapshotSemantics::default(),
                vec![SnapshotNode::Text(SnapshotText::new(
                    PresentationKey::from_node(NodeRef::new(12, 1).expect("node")),
                    String::from("nested"),
                ))],
            )),
        ];
        let element = SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(13, 1).expect("node")),
            "view",
            Vec::new(),
            Cow::Borrowed(&[]),
            None,
            SnapshotSemantics::default(),
            children.clone(),
        );
        assert_eq!(element.child_count(), 2);
        assert_eq!(
            element
                .children()
                .map(SnapshotNode::key)
                .collect::<Vec<_>>(),
            children.iter().map(SnapshotNode::key).collect::<Vec<_>>()
        );
        assert_eq!(element.text(), "left");
        assert!(!element.children_sequence().is_empty());
        assert_eq!(SnapshotChildren::default().len(), 0);
        assert_eq!(SnapshotChildren::default().iter().count(), 0);
    }

    #[test]
    fn rebuilding_a_child_sequence_shares_every_unaffected_chunk() {
        let handles: Vec<Arc<SnapshotNode>> = (0..40)
            .map(|slot| Arc::new(text_node(slot + 10, &format!("t{slot}"))))
            .collect();
        let first = SnapshotChildren::rebuild(None, handles.clone());
        let mut changed = handles.clone();
        let key = PresentationKey::from_node(NodeRef::new(99, 1).expect("node"));
        changed[20] = Arc::new(SnapshotNode::Text(SnapshotText::new(
            key,
            String::from("changed"),
        )));
        let second = SnapshotChildren::rebuild(Some(&first), changed);
        assert_eq!(second.len(), first.len());
        let old_chunks = first.chunks.as_deref().expect("chunked children");
        let new_chunks = second.chunks.as_deref().expect("chunked children");
        assert!(Arc::ptr_eq(&old_chunks[0], &new_chunks[0]));
        assert!(!Arc::ptr_eq(&old_chunks[1], &new_chunks[1]));
        assert!(Arc::ptr_eq(&old_chunks[2], &new_chunks[2]));
        assert_eq!(second.iter().nth(20).map(SnapshotNode::key), Some(key));
        assert_eq!(
            second.iter().nth(19).map(SnapshotNode::key),
            Some(handles[19].key())
        );

        // 同一批句柄再次装配：整段序列（含外层数组）共享。
        let again = SnapshotChildren::rebuild(Some(&first), handles);
        assert_eq!(again, first);
        assert!(matches!((&again.chunks, &first.chunks), (Some(a), Some(b)) if Arc::ptr_eq(a, b)));
    }

    #[test]
    fn an_element_reuses_its_previous_node_when_payload_and_children_match() {
        let old = SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(1, 1).expect("node")),
            "view",
            vec![SnapshotAttr {
                name: "role",
                value: SnapshotValue::Text(String::from("main")),
            }],
            Cow::Borrowed(&[]),
            None,
            SnapshotSemantics::default(),
            vec![text_node(2, "child")],
        );
        let parts = SnapshotElementParts::new(
            old.id(),
            "view",
            vec![SnapshotAttr {
                name: "role",
                value: SnapshotValue::Text(String::from("main")),
            }],
            Cow::Borrowed(&[]),
            None,
            SnapshotSemantics::default(),
        );
        let children = old.children_sequence().clone();
        assert!(SnapshotElement::rebuilt(&old, parts, children).is_none());

        let changed_parts = SnapshotElementParts::new(
            old.id(),
            "view",
            Vec::new(),
            Cow::Borrowed(&[]),
            None,
            SnapshotSemantics::default(),
        );
        let rebuilt = SnapshotElement::rebuilt(&old, changed_parts, SnapshotChildren::default());
        assert!(rebuilt.is_some(), "a payload change produces a new element");
        assert_ne!(rebuilt.unwrap(), old);
    }

    #[test]
    fn node_ref_and_presentation_key_round_trip() {
        let node = NodeRef::new(7, 3).expect("nonzero generation");
        assert_eq!(node.slot(), 7);
        assert_eq!(node.generation(), 3);
        assert_eq!(NodeRef::from_raw(node.raw()), Some(node));
        assert_eq!(NodeRef::new(0, 0), None);

        let key = PresentationKey::from_node(node);
        assert_eq!(key.raw(), node.raw());
    }
}
