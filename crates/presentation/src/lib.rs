//! runtime 与 renderer 之间的呈现输出契约（Tier 2）。
//!
//! 这里定义 runtime 发布、renderer 与宿主消费的全部数据类型：快照、增量、
//! 更新、节点身份、语义投影与行带元数据。本 crate 只依赖 `zenui-style` 的
//! 类型化声明，不依赖 runtime、view、render 或 facade，也不携带几何、闭包与
//! 运行时状态；快照里的 `StyleSet` 是 `zenui-style` 驻留表里的句柄，本 crate
//! 不持有注册表。`zenui` facade 与 `zenui-render` 共享同一份定义，快照→场景→
//! 表面的单向管线因此只有一个权威数据结构。
//!
//! 不变量：`NodeRef` 是唯一身份编码，`PresentationKey` 是它的公开投影；字段
//! 私有，构造与读取只经本 crate 的窄接口，doc-hidden 构造面不经 facade 导出。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use zenui_style::Length;
use zenui_style::cascade::{InlineDecl, StyleSet};
use zenui_style::vocabulary::{AttrKey, Role, access_key_character};

mod children;
mod editor;
mod identity;

use children::ElementsIter;
pub use children::{ChildrenIter, SnapshotChildren};
pub use identity::{NodeId, NodeRef, PresentationKey};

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
    pub(crate) row_band_rows: Vec<Arc<[SnapshotMountedRow]>>,
    pub(crate) revision: u64,
}

/// 内容等价；版本语义由 [`PresentationSnapshot`] 的相等性负责。
impl PartialEq for SnapshotRoot {
    fn eq(&self, other: &Self) -> bool {
        self.roots == other.roots
            && self.focus == other.focus
            && self.appearance == other.appearance
            && self.row_bands == other.row_bands
            && self.row_band_rows == other.row_band_rows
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

/// 一个窗口化 `For` 的行带元数据；宿主据此把容器滚动偏移换算成行窗口。
///
/// `top` 与 `bottom` 分别是行带起点与终点处的 spacer 元素，`container` 是按基础声明
/// 推导的滚动容器（尺寸条件可以按环境设置溢出，运行时无法求值；场景发布的
/// `SceneRowBand` 按解析后的样式重新解析容器），`first_row` 是当前窗口的起始行，
/// `mounted_rows` 是当前窗口内实际已挂载的行数，`total_rows` 是完整行数。逐行的精确
/// 逻辑下标与直接根元素数通过 [`PresentationSnapshot::row_band_mounted_rows`] 读取。
/// 行高是已声明的外层行槽高度；几何在场景构建时才解析成逻辑点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotRowBand {
    pub(crate) key: u64,
    pub(crate) top: NodeId,
    pub(crate) bottom: NodeId,
    pub(crate) container: Option<NodeId>,
    pub(crate) row_height: Length,
    pub(crate) first_row: usize,
    pub(crate) mounted_rows: usize,
    pub(crate) total_rows: usize,
}

impl SnapshotRowBand {
    /// runtime 专用：构建已提交行带的元数据。
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        key: u64,
        top: NodeId,
        bottom: NodeId,
        container: Option<NodeId>,
        row_height: Length,
        first_row: usize,
        mounted_rows: usize,
        total_rows: usize,
    ) -> Self {
        Self {
            key,
            top,
            bottom,
            container,
            row_height,
            first_row,
            mounted_rows,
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

    /// 行带内容终点处的 spacer 元素。
    pub const fn bottom(self) -> NodeId {
        self.bottom
    }

    /// 行带所属的滚动容器元素；窗口根为 `None`。
    ///
    /// runtime 按已挂载祖先的声明溢出解析到最近的垂直裁剪元素。场景在
    /// 布局后的祖先链上复核，并以 `SceneRowBand` 报告实际视口的几何。
    pub const fn container(self) -> Option<NodeId> {
        self.container
    }

    /// 声明的统一行槽高度。
    pub const fn row_height(self) -> Length {
        self.row_height
    }

    /// 当前已挂载的起始行。
    pub const fn first_row(self) -> usize {
        self.first_row
    }

    /// 当前窗口内实际已挂载的行数。
    pub const fn mounted_rows(self) -> usize {
        self.mounted_rows
    }

    /// 完整行数；与当前挂载窗口无关。
    pub const fn total_rows(self) -> usize {
        self.total_rows
    }
}

/// 窗口化 `For` 中单个已挂载行的 0-based 逻辑行下标与直接根元素数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SnapshotMountedRow {
    pub(crate) row_index: usize,
    pub(crate) element_count: usize,
}

impl SnapshotMountedRow {
    /// runtime 专用：构造单个已挂载行的逻辑位置与直接根元素数记录。
    #[doc(hidden)]
    pub const fn new(row_index: usize, element_count: usize) -> Self {
        Self {
            row_index,
            element_count,
        }
    }

    /// 本行在完整行集中的 0-based 逻辑行下标。
    pub const fn row_index(self) -> usize {
        self.row_index
    }

    /// 本行直接贡献到父元素快照子序列中的元素节点数（不含纯文本节点）。
    pub const fn element_count(self) -> usize {
        self.element_count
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
                row_band_rows: Vec::new(),
                revision,
            }),
        }
    }

    /// runtime 专用：为快照附加各窗口化 `For` 行带的逐行逻辑下标与直接根元素数。
    #[doc(hidden)]
    pub fn with_row_band_rows(self, row_band_rows: Vec<Arc<[SnapshotMountedRow]>>) -> Self {
        let mut root = match Arc::try_unwrap(self.root) {
            Ok(root) => root,
            Err(shared) => SnapshotRoot {
                roots: shared.roots.clone(),
                focus: shared.focus,
                appearance: shared.appearance,
                row_bands: shared.row_bands.clone(),
                row_band_rows: shared.row_band_rows.clone(),
                revision: shared.revision,
            },
        };
        root.row_band_rows = row_band_rows;
        Self {
            root: Arc::new(root),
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

    /// 按行带下标读取该窗口化 `For` 的逐行逻辑下标与直接根元素数；未提供时为 `None`。
    pub fn row_band_mounted_rows(&self, band_index: usize) -> Option<&[SnapshotMountedRow]> {
        self.root.row_band_rows.get(band_index).map(Arc::as_ref)
    }

    /// runtime 专用：O(1) 共享复制逐行元数据表供未变帧复用。
    #[doc(hidden)]
    pub fn row_band_rows_cloned(&self) -> Vec<Arc<[SnapshotMountedRow]>> {
        self.root.row_band_rows.clone()
    }

    /// 比较两份快照的全部行带元数据及逐行逻辑下标/元素计数是否完全一致。
    pub fn row_bands_eq(&self, other: &Self) -> bool {
        self.root.row_bands == other.root.row_bands
            && self.root.row_band_rows == other.root.row_band_rows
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

    /// 按类型化 `label` 语义查找已提交元素。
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
            row_bands_changed: !previous.row_bands_eq(current),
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
                || left.style_set != right.style_set
                || left.extras != right.extras
                || left.semantics != right.semantics
        }
        (SnapshotNode::Text(left), SnapshotNode::Text(right)) => left.text != right.text,
        _ => true,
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

/// 快照节点的头预算：`SnapshotNode`（元素槽头与文本槽头的联合）必须落在 64–96 B。
///
/// 元素槽头把 `NodeId` 拆成 `NodeRef` 与 runtime 以省下一次对齐填充，
/// attrs/edit/children 全部外置；旧 `StyleList` 退役后每个元素仅持 4 B `StyleSet` 句柄。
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

/// 按需装箱的元素附加状态：文本编辑状态与动态级联 inline 声明。
///
/// 绝大多数元素二者皆空，此时 `SnapshotElement::extras` 为 `None`（零堆分配），
/// 同时把 `SnapshotNode` 稳定控制在 104 B 预算内。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotElementExtras {
    pub(crate) edit: Option<TextEditState>,
    pub(crate) inline_decls: Box<[InlineDecl]>,
}

impl SnapshotElementExtras {
    fn from_parts(
        edit: Option<TextEditState>,
        inline_decls: Box<[InlineDecl]>,
    ) -> Option<Box<Self>> {
        if edit.is_none() && inline_decls.is_empty() {
            None
        } else {
            Some(Box::new(Self { edit, inline_decls }))
        }
    }
}

/// 一个已提交元素：稳定身份、tag、呈现属性和已提交子节点顺序。
///
/// 槽头落在 64–104 B 预算内，见 [`SnapshotNode`] 的断言。`NodeId` 由 `NodeRef`
/// 与 runtime 重建；attrs 以 boxed slice 持有，edit 与动态 inline 声明仅在出现时
/// 经 `extras` 装箱；children 是不可变持久序列，未变化的子序列跨 revision 共享。
/// 可聚焦性与已挂载动作内联保存；类型化语义（角色、状态、方向、层级、值范围与关系）
/// 只在出现时经共享句柄分配，因此纯可聚焦元素不增加堆分配。语义与属性来自同一份已提交值。
#[derive(Clone, PartialEq, Eq)]
pub struct SnapshotElement {
    pub(crate) node: NodeRef,
    pub(crate) runtime: u32,
    pub(crate) focusable: bool,
    pub(crate) actions: SnapshotActions,
    pub(crate) tag: &'static str,
    pub(crate) attrs: Box<[SnapshotAttr]>,
    pub(crate) style_set: StyleSet,
    pub(crate) extras: Option<Box<SnapshotElementExtras>>,
    pub(crate) semantics: Option<Arc<SnapshotRichSemantics>>,
    pub(crate) children: SnapshotChildren,
}

impl fmt::Debug for SnapshotElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 保持与字段内联 `id: NodeId` 时相同的诊断形状。
        f.debug_struct("SnapshotElement")
            .field("id", &self.id())
            .field("tag", &self.tag)
            .field("attrs", &self.attrs)
            .field("style_set", &self.style_set)
            .field("edit", &self.edit())
            .field("inline_decls", &self.inline_decls())
            .field("semantics", &self.semantics())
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
    style_set: StyleSet,
    edit: Option<TextEditState>,
    inline_decls: Box<[InlineDecl]>,
    semantics: SnapshotSemantics,
}

impl SnapshotElementParts {
    /// runtime 专用：收集一个已提交元素的全部载荷字段。
    #[doc(hidden)]
    pub fn new(
        id: NodeId,
        tag: &'static str,
        attrs: Vec<SnapshotAttr>,
        edit: Option<TextEditState>,
        semantics: SnapshotSemantics,
    ) -> Self {
        Self {
            node: id.node(),
            runtime: id.runtime_id(),
            tag,
            attrs: attrs.into_boxed_slice(),
            style_set: StyleSet::EMPTY,
            edit,
            inline_decls: Box::new([]),
            semantics,
        }
    }

    /// runtime 专用：登记元素挂载时合成的样式集句柄。
    #[doc(hidden)]
    #[must_use]
    pub fn with_style_set(mut self, style_set: StyleSet) -> Self {
        self.style_set = style_set;
        self
    }

    /// runtime 专用：登记元素当前帧的动态级联 inline 声明（不进入有界 `StyleSet` 驻留池）。
    #[doc(hidden)]
    #[must_use]
    pub fn with_inline_decls(mut self, inline_decls: Vec<InlineDecl>) -> Self {
        self.inline_decls = inline_decls.into_boxed_slice();
        self
    }

    /// 载荷内容是否与该元素相同；语义投影的任意字段变化都计为不同。
    #[doc(hidden)]
    pub fn matches(&self, element: &SnapshotElement) -> bool {
        self.node == element.node
            && self.runtime == element.runtime
            && self.tag == element.tag
            && self.attrs == element.attrs
            && self.style_set == element.style_set
            && self.edit.as_ref() == element.edit()
            && self.inline_decls.as_ref() == element.inline_decls()
            && self.semantics == element.semantics()
    }

    /// runtime 专用：把载荷装配成元素；调用方负责子序列共享。
    #[doc(hidden)]
    pub fn into_element(self, children: SnapshotChildren) -> SnapshotElement {
        SnapshotElement {
            node: self.node,
            runtime: self.runtime,
            focusable: self.semantics.focusable,
            actions: self.semantics.actions,
            tag: self.tag,
            attrs: self.attrs,
            style_set: self.style_set,
            extras: SnapshotElementExtras::from_parts(self.edit, self.inline_decls),
            semantics: self.semantics.rich,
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
        edit: Option<TextEditState>,
        semantics: SnapshotSemantics,
        children: Vec<SnapshotNode>,
    ) -> Self {
        Self {
            node: id.node(),
            runtime: id.runtime_id(),
            focusable: semantics.focusable,
            actions: semantics.actions,
            tag,
            attrs: attrs.into_boxed_slice(),
            style_set: StyleSet::EMPTY,
            extras: SnapshotElementExtras::from_parts(edit, Box::new([])),
            semantics: semantics.rich,
            children: SnapshotChildren::from_nodes(children),
        }
    }

    /// runtime 专用：登记元素挂载时合成的样式集句柄。
    #[doc(hidden)]
    #[must_use]
    pub fn with_style_set(mut self, style_set: StyleSet) -> Self {
        self.style_set = style_set;
        self
    }

    /// runtime 专用：登记元素的动态级联 inline 声明。
    #[doc(hidden)]
    #[must_use]
    pub fn with_inline_decls(mut self, inline_decls: Vec<InlineDecl>) -> Self {
        let edit = self.extras.take().and_then(|e| e.edit);
        self.extras = SnapshotElementExtras::from_parts(edit, inline_decls.into_boxed_slice());
        self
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

    /// 已解析的数据属性，保持声明顺序。
    ///
    /// 这里只有 `value`、`checked`、`disabled`、`id`、`type` 与未登记的原始
    /// 属性；角色、名称、状态、方向、层级、值范围与关系只经
    /// [`Self::semantics`] 发布。未解析的属性不出现；checkbox 例外，其
    /// `checked` 始终反映已提交的本地状态。
    pub fn attrs(&self) -> &[SnapshotAttr] {
        &self.attrs
    }

    /// 按名称查找已解析的数据属性；语义属性不会命中。
    pub fn attr(&self, name: &str) -> Option<&SnapshotAttr> {
        self.attrs.iter().find(|attr| attr.name == name)
    }

    /// 元素挂载时合成的样式集句柄：按原点分层的 sheet 列表。
    ///
    /// 句柄在挂载时驻留一次，快照只携带它，不携带解析后的样式与主题。inline
    /// 声明随快照集成一并进入句柄。
    pub const fn style_set(&self) -> StyleSet {
        self.style_set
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
        let (start, end) = self.edit()?.selection()?;
        if start >= end {
            return None;
        }
        let value = self.text_value()?;
        let selected: String = value.chars().skip(start).take(end - start).collect();
        (!selected.is_empty()).then_some(selected)
    }

    /// 类型化语义中的辅助技术名称；`label` 与旧名 `aria:label` 都投影到这里。
    pub fn label(&self) -> Option<&str> {
        self.semantics
            .as_deref()
            .and_then(SnapshotRichSemantics::label)
    }

    /// `disabled` 是否为真；缺省属性视为未禁用。
    ///
    /// `disabled` 是数据属性，继续经 [`Self::attrs`] 发布。
    pub fn disabled(&self) -> bool {
        self.attr("disabled").and_then(SnapshotAttr::as_bool) == Some(true)
    }

    /// `aria-disabled` 是否为真（`focusableWhenDisabled` 语义：可聚焦但语义禁用）。
    pub fn aria_disabled(&self) -> bool {
        self.semantic_state(SnapshotState::AriaDisabled) == Some(true)
    }

    /// `inert` 是否为真；惰性子树对命中、焦点与无障碍整体不可见。
    pub fn inert(&self) -> bool {
        self.attr("inert").and_then(SnapshotAttr::as_bool) == Some(true)
    }

    /// `persistent` 是否为真；持久浮层（如 Toast）豁免模态层指针拦截。
    pub fn persistent(&self) -> bool {
        self.attr("persistent").and_then(SnapshotAttr::as_bool) == Some(true)
    }

    /// 将本元素的类型化无障碍语义与 `<overlay open>` 状态统一投影为标准 CSS 属性键值对
    ///（`role`、`aria-*`、`data-open`/`data-closed`/`data-state` 等），供级联元素树与运行时
    /// 静态选择器过滤共享唯一事实源（显式作者属性由调用方保留优先）。
    pub fn for_each_projected_css_attr(&self, mut visit: impl FnMut(&'static str, &str)) {
        let mut saw_open_attr = false;
        let mut saw_data_state = false;
        self.semantics()
            .for_each_projected_css_attr(self.disabled(), |name, value| {
                if name == "data-open" || name == "data-closed" {
                    saw_open_attr = true;
                }
                if name == "data-state" {
                    saw_data_state = true;
                }
                visit(name, value);
            });
        if let Some(open) = self.attr("open").and_then(SnapshotAttr::as_bool) {
            if !saw_open_attr {
                visit(if open { "data-open" } else { "data-closed" }, "");
            }
            if !saw_data_state {
                visit("data-state", if open { "open" } else { "closed" });
            }
        }
    }

    /// `access-key` 数据属性的已解析助记符；缺失或不是单个字符时为 `None`。
    ///
    /// 这是渲染下划线、runtime 激活与 UIA AccessKey 共用的唯一读取入口；
    /// 解析规则见 [`zenui_style::vocabulary::access_key_character`]。
    pub fn access_key(&self) -> Option<char> {
        self.attr("access-key")
            .and_then(SnapshotAttr::as_text)
            .and_then(access_key_character)
    }

    /// `checked` 属性的布尔值；复选框的本地勾选在快照构建时写入该数据属性。
    pub fn checked(&self) -> Option<bool> {
        self.attr("checked").and_then(SnapshotAttr::as_bool)
    }

    /// 类型化语义中的按下状态；缺失或为 `false` 时返回 `false`。
    pub fn pressed(&self) -> bool {
        self.semantic_state(SnapshotState::Pressed) == Some(true)
    }

    /// `checked` 或按下状态的布尔切换值；两者都缺失时为 `None`。
    ///
    /// 复选框的 `checked` 优先于语义 `pressed`。UIA Toggle pattern 的存在性
    /// 与切换目标都使用这一个定义。
    pub fn toggle_state(&self) -> Option<bool> {
        self.checked()
            .or_else(|| self.semantic_state(SnapshotState::Checked))
            .or_else(|| self.semantic_state(SnapshotState::Pressed))
    }

    /// 三态语义状态；属性未出现时返回 `None`。
    ///
    /// 直接读取共享语义句柄，不经过 [`Self::semantics`] 的句柄拷贝。
    fn semantic_state(&self, state: SnapshotState) -> Option<bool> {
        self.semantics
            .as_deref()
            .and_then(|rich| rich.states.get(state))
    }

    /// 文本输入控件的本地编辑状态；其他元素为 `None`。
    pub fn edit(&self) -> Option<&TextEditState> {
        self.extras.as_deref().and_then(|e| e.edit.as_ref())
    }

    /// 元素的动态级联 inline 声明（按源码顺序，无动态 `style:*` 时为空切片且零分配）。
    pub fn inline_decls(&self) -> &[InlineDecl] {
        self.extras.as_deref().map_or(&[], |e| &e.inline_decls)
    }

    /// 直接子节点数。
    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// 按呈现顺序下标 O(1) 访问直接子节点；越界返回 `None`。
    pub fn child(&self, index: usize) -> Option<&SnapshotNode> {
        self.children.get(index)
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

    /// 语义投影：键盘可聚焦性、已挂载的用户动作与类型化语义。
    ///
    /// `focusable` 不考虑 `disabled`，也不表达可见性；未挂载、被过滤或不在
    /// 行窗口内的元素不出现在快照中。消费者把本值与 [`Self::disabled`]
    /// 组合计算实际的可聚焦性。角色、名称、状态、方向、层级、值范围与关系
    /// 只在本投影里发布，数据属性在 [`Self::attrs`]。
    pub fn semantics(&self) -> SnapshotSemantics {
        SnapshotSemantics {
            focusable: self.focusable,
            actions: self.actions,
            rich: self.semantics.clone(),
        }
    }
}

/// 一个已提交元素的语义投影：固有键盘可聚焦性、已挂载的用户动作与
/// 类型化语义字段。
///
/// 这是 UIA 需要的运行时时序投影，不包含平台 provider。`focusable` 只表示
/// 元素的种类或 focus/blur 处理器允许键盘聚焦；`disabled` 与可见性仍是独立
/// 状态，由消费者组合。角色、名称、状态、方向、层级、值范围与关系是角色与
/// ARIA 语义的唯一来源；[`SnapshotElement::attrs`] 只发布数据属性。新增动作
/// 扩展 [`SnapshotAction`]，新增三态状态扩展 [`SnapshotState`]。
///
/// `focusable`/`actions` 内联在快照元素上；富语义经共享句柄持有，纯可聚焦
/// 元素没有额外分配。[`SnapshotElement::semantics`] 返回本类型时只拷贝两个
/// 内联字段并共享富语义句柄。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotSemantics {
    focusable: bool,
    actions: SnapshotActions,
    rich: Option<Arc<SnapshotRichSemantics>>,
}

impl SnapshotSemantics {
    /// runtime 专用：记录一个元素的固有可聚焦性与已挂载动作。
    #[doc(hidden)]
    pub const fn new(focusable: bool, actions: SnapshotActions) -> Self {
        Self {
            focusable,
            actions,
            rich: None,
        }
    }

    /// 为手工构造的快照设置类型化角色。
    ///
    /// 角色只来自封闭的 [`Role`]；没有字符串入口。
    pub fn with_role(mut self, role: Role) -> Self {
        self.set_role(role);
        self
    }

    /// 为手工构造的快照设置辅助技术名称。
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.set_label(label);
        self
    }

    /// 为手工构造的快照设置三态状态。
    pub fn with_state(mut self, state: SnapshotState, value: bool) -> Self {
        self.set_state_value(state, Some(value));
        self
    }

    /// runtime 专用：把类型化角色写进语义。
    #[doc(hidden)]
    pub fn set_role(&mut self, role: Role) {
        self.rich_mut().role = Some(role);
    }

    /// runtime 专用：把已提交的名称文本写进语义。
    #[doc(hidden)]
    pub fn set_label(&mut self, label: impl Into<String>) {
        self.rich_mut().label = Some(label.into());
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

    /// 类型化语义角色；没有声明角色时为 `None`。
    ///
    /// 宏只接受登记过的字面量或 `Read<Role>`；运行时绑定直接保存 `Role`，
    /// 不存在字符串回退。
    pub fn role(&self) -> Option<Role> {
        self.rich.as_deref().and_then(|rich| rich.role)
    }

    /// 辅助技术名称；`label` 与旧名 `aria:label` 同源。
    pub fn label(&self) -> Option<&str> {
        self.rich.as_deref().and_then(SnapshotRichSemantics::label)
    }

    /// 三态语义状态；属性未出现时为 `None`，出现时区分 `false` 与 `true`。
    pub fn state(&self, state: SnapshotState) -> Option<bool> {
        self.rich.as_deref().and_then(|rich| rich.states.get(state))
    }

    /// 方向语义；`orientation` 属性缺失或无法识别时为 `None`。
    pub fn orientation(&self) -> Option<SnapshotOrientation> {
        self.rich.as_deref().and_then(|rich| rich.orientation)
    }

    /// 层级语义；`level` 属性缺失或不在 `1..=255` 时为 `None`。
    pub fn level(&self) -> Option<u8> {
        self.rich.as_deref().and_then(|rich| rich.level)
    }

    /// 列头的排序方向；`sort` 属性缺失或无法识别时为 `None`。
    pub fn sort_direction(&self) -> Option<SnapshotSortDirection> {
        self.rich.as_deref().and_then(|rich| rich.sort_direction)
    }

    /// 单元格声明的零基逻辑列号；`column-index` 缺失或无法解析时为 `None`。
    pub fn column_index(&self) -> Option<u32> {
        self.rich.as_deref().and_then(|rich| rich.column_index)
    }

    /// 表格声明的总列数；`column-count` 缺失或无法解析时为 `None`。
    pub fn column_count(&self) -> Option<u32> {
        self.rich.as_deref().and_then(|rich| rich.column_count)
    }

    /// 数值范围语义；下界、上界与步长都缺失时为 `None`。
    pub fn value_range(&self) -> Option<SnapshotValueRange> {
        self.rich.as_deref().and_then(|rich| rich.value_range)
    }

    /// 模态模式；支持布尔 `modal={true|false}` 与字符串 `modal="trap-focus"|"pointer"`。
    pub fn modal_mode(&self) -> Option<SnapshotModalMode> {
        self.rich.as_deref().and_then(|rich| rich.modal_mode)
    }

    /// 关联弹层类型（`aria-haspopup`）。
    pub fn has_popup(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.has_popup.as_deref())
    }

    /// 当前项指示（`aria-current`）。
    pub fn current(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.current.as_deref())
    }

    /// 显式实时区域播报策略（`aria-live`）。
    pub fn live(&self) -> Option<SnapshotLive> {
        self.rich.as_deref().and_then(|rich| rich.live)
    }

    /// 自动完成模式（`aria-autocomplete`）。
    pub fn auto_complete(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.auto_complete.as_deref())
    }

    /// 人类可读数值文本（`aria-valuetext`）。
    pub fn value_text(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.value_text.as_deref())
    }

    /// 显式 1-based 集合位置（`aria-posinset`）。
    pub fn pos_in_set(&self) -> Option<u32> {
        self.rich.as_deref().and_then(|rich| rich.pos_in_set)
    }

    /// 显式集合总数（`aria-setsize`，`-1` 表示未知）。
    pub fn set_size(&self) -> Option<i32> {
        self.rich.as_deref().and_then(|rich| rich.set_size)
    }

    /// 元素关系语义；没有任何关系时为 `None`。
    pub fn relations(&self) -> Option<&SnapshotRelations> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.relations.as_ref())
    }

    /// 将类型化无障碍语义投影为对应的标准 CSS 属性键值对（`role`、`aria-*`、`data-state`），
    /// 供级联元素树与运行时静态主体过滤共用同一事实源（显式作者属性由调用方保留优先）。
    pub fn for_each_projected_css_attr(
        &self,
        disabled: bool,
        mut visit: impl FnMut(&'static str, &str),
    ) {
        if let Some(role) = self.role() {
            visit("role", role.name());
        }
        let bool_pairs = [
            (SnapshotState::Expanded, "aria-expanded"),
            (SnapshotState::Selected, "aria-selected"),
            (SnapshotState::Pressed, "aria-pressed"),
            (SnapshotState::Invalid, "aria-invalid"),
            (SnapshotState::ReadOnly, "aria-readonly"),
            (SnapshotState::Required, "aria-required"),
            (SnapshotState::Modal, "aria-modal"),
            (SnapshotState::AriaHidden, "aria-hidden"),
            (SnapshotState::Busy, "aria-busy"),
            (SnapshotState::Atomic, "aria-atomic"),
        ];
        for (state, name) in bool_pairs {
            if let Some(v) = self.state(state) {
                visit(name, if v { "true" } else { "false" });
            }
        }
        if self.state(SnapshotState::Indeterminate) == Some(true) {
            visit("aria-checked", "mixed");
            visit("data-indeterminate", "");
        } else if let Some(checked) = self.state(SnapshotState::Checked) {
            visit("aria-checked", if checked { "true" } else { "false" });
            visit(
                if checked {
                    "data-checked"
                } else {
                    "data-unchecked"
                },
                "",
            );
        }
        if disabled || self.state(SnapshotState::AriaDisabled) == Some(true) {
            visit("aria-disabled", "true");
            visit("data-disabled", "");
        } else if self.state(SnapshotState::AriaDisabled) == Some(false) {
            visit("aria-disabled", "false");
        }
        if let Some(expanded) = self.state(SnapshotState::Expanded) {
            visit(if expanded { "data-open" } else { "data-closed" }, "");
        }
        if self.state(SnapshotState::Selected) == Some(true) {
            visit("data-selected", "");
        }
        if self.state(SnapshotState::Highlighted) == Some(true) {
            visit("data-highlighted", "");
        }
        if self.state(SnapshotState::Pressed) == Some(true) {
            visit("data-pressed", "");
        }
        if self.state(SnapshotState::Invalid) == Some(true) {
            visit("data-invalid", "");
        }
        if self.state(SnapshotState::ReadOnly) == Some(true) {
            visit("data-readonly", "");
        }
        if self.state(SnapshotState::Required) == Some(true) {
            visit("data-required", "");
        }
        if self.state(SnapshotState::Busy) == Some(true) {
            visit("data-busy", "");
        }
        if let Some(popup) = self.has_popup() {
            visit("aria-haspopup", popup);
        }
        if let Some(current) = self.current() {
            visit("aria-current", current);
            if current != "false" {
                visit("data-current", current);
            }
        }
        if let Some(live) = self.live() {
            visit(
                "aria-live",
                match live {
                    SnapshotLive::Off => "off",
                    SnapshotLive::Polite => "polite",
                    SnapshotLive::Assertive => "assertive",
                },
            );
        }
        if let Some(ac) = self.auto_complete() {
            visit("aria-autocomplete", ac);
        }
        if let Some(vt) = self.value_text() {
            visit("aria-valuetext", vt);
        }
        if let Some(orient) = self.orientation() {
            let orient_str = match orient {
                SnapshotOrientation::Horizontal => "horizontal",
                SnapshotOrientation::Vertical => "vertical",
            };
            visit("aria-orientation", orient_str);
            visit("data-orientation", orient_str);
            visit(
                match orient {
                    SnapshotOrientation::Horizontal => "data-horizontal",
                    SnapshotOrientation::Vertical => "data-vertical",
                },
                "",
            );
        }
        if let Some(sort) = self.sort_direction() {
            visit(
                "aria-sort",
                match sort {
                    SnapshotSortDirection::Ascending => "ascending",
                    SnapshotSortDirection::Descending => "descending",
                },
            );
        }
        let projected_state = if let Some(expanded) = self.state(SnapshotState::Expanded) {
            Some(if expanded { "open" } else { "closed" })
        } else if self.state(SnapshotState::Indeterminate) == Some(true) {
            Some("indeterminate")
        } else if let Some(checked) = self.state(SnapshotState::Checked) {
            Some(if checked { "checked" } else { "unchecked" })
        } else if let Some(pressed) = self.state(SnapshotState::Pressed) {
            Some(if pressed { "on" } else { "off" })
        } else if let Some(selected) = self.state(SnapshotState::Selected) {
            Some(if selected { "active" } else { "inactive" })
        } else {
            None
        };
        if let Some(state_str) = projected_state {
            visit("data-state", state_str);
        }
    }

    /// runtime 专用：把一条已提交的文本或布尔语义属性投影进语义。
    ///
    /// 角色不经过本方法：类型化 `Role` 绑定由 [`Self::set_role`] 直接写入，
    /// 不存在字符串解析回退。无法识别的方向、层级与数值不产生对应语义；
    /// 状态只接受布尔值（`modal` 额外接受 `"trap-focus"` / `"pointer"`）。
    /// 没有产生富语义的属性不会触发分配。
    #[doc(hidden)]
    pub fn apply_attr(&mut self, key: AttrKey, value: &SnapshotValue) {
        match key {
            // 角色只来自类型化绑定；文本属性不是角色来源。
            AttrKey::Role => {}
            AttrKey::Label => {
                if let Some(label) = value.as_text() {
                    self.set_label(label);
                }
            }
            AttrKey::Pressed => self.set_state(SnapshotState::Pressed, value),
            AttrKey::Checked => self.set_state(SnapshotState::Checked, value),
            AttrKey::Highlighted => self.set_state(SnapshotState::Highlighted, value),
            AttrKey::Indeterminate => self.set_state(SnapshotState::Indeterminate, value),
            AttrKey::Selected => self.set_state(SnapshotState::Selected, value),
            AttrKey::MultiSelectable => self.set_state(SnapshotState::MultiSelectable, value),
            AttrKey::Expanded => self.set_state(SnapshotState::Expanded, value),
            AttrKey::ReadOnly => self.set_state(SnapshotState::ReadOnly, value),
            AttrKey::Required => self.set_state(SnapshotState::Required, value),
            AttrKey::Invalid => self.set_state(SnapshotState::Invalid, value),
            AttrKey::AriaDisabled => self.set_state(SnapshotState::AriaDisabled, value),
            AttrKey::AriaHidden => self.set_state(SnapshotState::AriaHidden, value),
            AttrKey::Busy => self.set_state(SnapshotState::Busy, value),
            AttrKey::Atomic => self.set_state(SnapshotState::Atomic, value),
            AttrKey::Modal => {
                if let Some(flag) = value.as_bool() {
                    self.set_state_value(SnapshotState::Modal, Some(flag));
                    self.rich_mut().modal_mode = Some(if flag {
                        SnapshotModalMode::Full
                    } else {
                        SnapshotModalMode::None
                    });
                } else if let Some(text) = value.as_text() {
                    let mode = match text.trim() {
                        "true" | "full" => Some(SnapshotModalMode::Full),
                        "trap-focus" => Some(SnapshotModalMode::TrapFocus),
                        "pointer" => Some(SnapshotModalMode::Pointer),
                        "false" | "none" => Some(SnapshotModalMode::None),
                        _ => None,
                    };
                    if let Some(mode) = mode {
                        self.set_state_value(
                            SnapshotState::Modal,
                            Some(mode != SnapshotModalMode::None),
                        );
                        self.rich_mut().modal_mode = Some(mode);
                    }
                }
            }
            AttrKey::HasPopup => {
                if let Some(text) = value.as_text() {
                    let t = text.trim();
                    if matches!(
                        t,
                        "true" | "false" | "menu" | "listbox" | "tree" | "grid" | "dialog"
                    ) {
                        self.rich_mut().has_popup = Some(t.to_owned());
                    }
                } else if let Some(flag) = value.as_bool() {
                    self.rich_mut().has_popup =
                        Some(if flag { "true" } else { "false" }.to_owned());
                }
            }
            AttrKey::Current => {
                if let Some(text) = value.as_text() {
                    let t = text.trim();
                    if matches!(
                        t,
                        "page" | "step" | "location" | "date" | "time" | "true" | "false"
                    ) {
                        self.rich_mut().current = Some(t.to_owned());
                    }
                } else if let Some(flag) = value.as_bool() {
                    self.rich_mut().current = Some(if flag { "true" } else { "false" }.to_owned());
                }
            }
            AttrKey::Live => {
                if let Some(text) = value.as_text() {
                    let live = match text.trim() {
                        "off" => Some(SnapshotLive::Off),
                        "polite" => Some(SnapshotLive::Polite),
                        "assertive" => Some(SnapshotLive::Assertive),
                        _ => None,
                    };
                    if let Some(live) = live {
                        self.rich_mut().live = Some(live);
                    }
                }
            }
            AttrKey::AutoComplete => {
                if let Some(text) = value.as_text() {
                    let t = text.trim();
                    if matches!(t, "inline" | "list" | "both" | "none") {
                        self.rich_mut().auto_complete = Some(t.to_owned());
                    }
                }
            }
            AttrKey::ValueText => {
                if let Some(text) = value.as_text() {
                    self.rich_mut().value_text = Some(text.to_owned());
                }
            }
            AttrKey::PosInSet => {
                if let Some(pos) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                    .filter(|pos| *pos > 0)
                {
                    self.rich_mut().pos_in_set = Some(pos);
                }
            }
            AttrKey::SetSize => {
                if let Some(size) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<i32>().ok())
                    .filter(|size| *size >= -1)
                {
                    self.rich_mut().set_size = Some(size);
                }
            }
            AttrKey::Orientation => {
                let orientation = value.as_text().and_then(|text| match text {
                    "horizontal" => Some(SnapshotOrientation::Horizontal),
                    "vertical" => Some(SnapshotOrientation::Vertical),
                    _ => None,
                });
                if let Some(orientation) = orientation {
                    self.rich_mut().orientation = Some(orientation);
                }
            }
            AttrKey::Level => {
                let level = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u8>().ok())
                    .filter(|level| *level > 0);
                if let Some(level) = level {
                    self.rich_mut().level = Some(level);
                }
            }
            AttrKey::ValueMin | AttrKey::ValueMax | AttrKey::ValueStep => {
                self.set_value_bound(key, value);
            }
            AttrKey::Sort => {
                let direction = value.as_text().and_then(|text| match text {
                    "ascending" => Some(SnapshotSortDirection::Ascending),
                    "descending" => Some(SnapshotSortDirection::Descending),
                    _ => None,
                });
                if let Some(direction) = direction {
                    self.rich_mut().sort_direction = Some(direction);
                }
            }
            AttrKey::ColumnIndex => {
                if let Some(index) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                {
                    self.rich_mut().column_index = Some(index);
                }
            }
            AttrKey::ColumnCount => {
                if let Some(count) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                {
                    self.rich_mut().column_count = Some(count);
                }
            }
            // 关系只经 `apply_relation_node` / `apply_relation_nodes` 发布已解析的元素身份；
            // 文本值不是关系来源，和未知形状一样被忽略。
            AttrKey::LabelledBy
            | AttrKey::DescribedBy
            | AttrKey::ErrorMessage
            | AttrKey::Controls
            | AttrKey::Owns
            | AttrKey::ActiveDescendant
            | AttrKey::Anchor => {}
            // 数据属性不产生语义；overlay 放置键、图标/图像名称、替代文本与
            // tab 顺序由消费者读取快照属性列表。
            AttrKey::Value
            | AttrKey::Disabled
            | AttrKey::Inert
            | AttrKey::Persistent
            | AttrKey::Id
            | AttrKey::Dir
            | AttrKey::Type
            | AttrKey::Name
            | AttrKey::Alt
            | AttrKey::Handle
            | AttrKey::Multiline
            | AttrKey::Rows
            | AttrKey::Placeholder
            | AttrKey::Password
            | AttrKey::MaxLength
            | AttrKey::TabIndex
            | AttrKey::AccessKey
            | AttrKey::Open
            | AttrKey::Side
            | AttrKey::Align
            | AttrKey::Offset
            | AttrKey::AlignOffset
            | AttrKey::Collision
            | AttrKey::CollisionPadding
            | AttrKey::ArrowPadding
            | AttrKey::AnchorX
            | AttrKey::AnchorY
            | AttrKey::Frame
            | AttrKey::SlideFrom
            | AttrKey::HitTransparent
            | AttrKey::AnchorFacts => {}
        }
    }

    /// runtime 专用：发布一条已解析到节点身份的关系语义。
    ///
    /// 只有关系键生效；目标来自 `ElementRef` 的当前绑定，已提交目标不再按
    /// 字符串 id、标签或结构回退。对多目标关系键（`labelled-by`、`described-by`、
    /// `controls`、`owns`）按声明顺序去重追加。
    #[doc(hidden)]
    pub fn apply_relation_node(&mut self, key: AttrKey, target: NodeId) {
        self.rich_mut()
            .relations
            .get_or_insert_with(SnapshotRelations::default)
            .add_node(key, target);
    }

    /// runtime 专用：发布多目标关系语义（按顺序去重替换同键目标列表）。
    #[doc(hidden)]
    pub fn apply_relation_nodes(&mut self, key: AttrKey, targets: &[NodeId]) {
        if targets.is_empty() {
            return;
        }
        let relations = self
            .rich_mut()
            .relations
            .get_or_insert_with(SnapshotRelations::default);
        relations.clear_node(key);
        for &target in targets {
            relations.add_node(key, target);
        }
    }

    /// runtime 专用：清除一条已提交关系语义。
    ///
    /// 动态 active descendant 由能力接管后，失效目标必须清除而不是回退到
    /// 同键的静态关系；没有关系句柄时是静默无操作。
    #[doc(hidden)]
    pub fn clear_relation_node(&mut self, key: AttrKey) {
        if let Some(relations) = self.rich_mut().relations.as_mut() {
            relations.clear_node(key);
        }
    }

    fn rich_mut(&mut self) -> &mut SnapshotRichSemantics {
        Arc::make_mut(
            self.rich
                .get_or_insert_with(|| Arc::new(SnapshotRichSemantics::default())),
        )
    }

    fn set_state(&mut self, state: SnapshotState, value: &SnapshotValue) {
        if let Some(value) = value.as_bool() {
            self.set_state_value(state, Some(value));
        }
    }

    fn set_state_value(&mut self, state: SnapshotState, value: Option<bool>) {
        self.rich_mut().states.set(state, value);
    }

    fn set_value_bound(&mut self, key: AttrKey, value: &SnapshotValue) {
        let parsed = value
            .as_text()
            .and_then(|text| text.trim().parse::<f64>().ok())
            .filter(|number| number.is_finite());
        let Some(parsed) = parsed else {
            return;
        };
        // 非正步长无法量化取值，按缺失处理而不是制造零增量；无效输入也
        // 不分配空的范围语义。
        if key == AttrKey::ValueStep && parsed <= 0.0 {
            return;
        }
        let rich = self.rich_mut();
        let mut range = rich.value_range.unwrap_or_default();
        match key {
            AttrKey::ValueMin => range.min = Some(parsed),
            AttrKey::ValueMax => range.max = Some(parsed),
            AttrKey::ValueStep => range.step = Some(parsed),
            _ => return,
        }
        rich.value_range = Some(range);
    }
}

/// 元素的类型化语义载荷；只在出现非默认语义时分配。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotRichSemantics {
    role: Option<Role>,
    label: Option<String>,
    states: SnapshotStates,
    modal_mode: Option<SnapshotModalMode>,
    has_popup: Option<String>,
    current: Option<String>,
    live: Option<SnapshotLive>,
    auto_complete: Option<String>,
    value_text: Option<String>,
    pos_in_set: Option<u32>,
    set_size: Option<i32>,
    orientation: Option<SnapshotOrientation>,
    level: Option<u8>,
    sort_direction: Option<SnapshotSortDirection>,
    column_index: Option<u32>,
    column_count: Option<u32>,
    value_range: Option<SnapshotValueRange>,
    relations: Option<SnapshotRelations>,
}

impl SnapshotRichSemantics {
    fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
}

/// 浮层模态模式：`Full` 同时拦截焦点与背景指针，`TrapFocus` 仅锁焦点，`Pointer` 仅拦截背景指针。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotModalMode {
    /// 非模态。
    None,
    /// 完整模态：锁定焦点并拦截背景指针。
    Full,
    /// 仅锁定键盘焦点，允许外部指针穿透。
    TrapFocus,
    /// 仅拦截外部指针交互，不强制锁定键盘焦点。
    Pointer,
}

/// 实时区域显式播报策略（`aria-live`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotLive {
    /// 关闭播报。
    Off,
    /// 礼貌播报。
    Polite,
    /// 立即打断播报。
    Assertive,
}

/// 快照语义的三态状态；属性缺失时没有条目，出现时区分 `false` 与 `true`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotState {
    /// 选中状态；列表项、标签等复合控件使用。
    Selected,
    /// 选择容器是否支持多选；只影响容器的 Selection 能力。
    MultiSelectable,
    /// 展开状态；树项、菜单与折叠区域使用。
    Expanded,
    /// 按下状态；宏的 `pressed`（旧名 `aria:pressed`）投影到这里。
    Pressed,
    /// 勾选状态；与快照数据属性 `checked` 同源。
    Checked,
    /// 高亮状态；列表、菜单的键盘选中项或指针高亮项。
    Highlighted,
    /// 部分选中状态；复选框的第三态。
    Indeterminate,
    /// 只读状态。
    ReadOnly,
    /// 必填状态。
    Required,
    /// 无效状态。
    Invalid,
    /// 模态焦点作用域；`dialog`/`alertdialog` 上的 `modal` 属性投影到这里。
    Modal,
    /// WAI-ARIA 语义禁用（`aria-disabled`）；保留焦点与键盘遍历。
    AriaDisabled,
    /// 从无障碍树隐藏（`aria-hidden`）。
    AriaHidden,
    /// 区域繁忙/更新中（`aria-busy`）。
    Busy,
    /// 实时区域原子播报（`aria-atomic`）。
    Atomic,
}

impl SnapshotState {
    const fn index(self) -> usize {
        match self {
            Self::Selected => 0,
            Self::MultiSelectable => 1,
            Self::Expanded => 2,
            Self::Pressed => 3,
            Self::Checked => 4,
            Self::Highlighted => 5,
            Self::Indeterminate => 6,
            Self::ReadOnly => 7,
            Self::Required => 8,
            Self::Invalid => 9,
            Self::Modal => 10,
            Self::AriaDisabled => 11,
            Self::AriaHidden => 12,
            Self::Busy => 13,
            Self::Atomic => 14,
        }
    }
}

/// 三态状态的存储；每项独立，缺省与 `Some(false)` 不同。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SnapshotStates([Option<bool>; 15]);

impl SnapshotStates {
    fn get(self, state: SnapshotState) -> Option<bool> {
        self.0[state.index()]
    }

    fn set(&mut self, state: SnapshotState, value: Option<bool>) {
        self.0[state.index()] = value;
    }
}

/// 文本与布局的书写方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotOrientation {
    /// 水平方向。
    Horizontal,
    /// 垂直方向。
    Vertical,
}

/// 列头的排序方向；`sort` 语义只接受这两个值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotSortDirection {
    /// 升序。
    Ascending,
    /// 降序。
    Descending,
}

/// 数值范围语义：`min`、`max` 与 `step` 都可缺失。
///
/// 相等性按 IEEE 754 位模式比较，因此快照差分把 NaN 视为与自身相等，
/// 并把 `-0.0` 与 `0.0` 视为不同。
#[derive(Clone, Copy, Debug, Default)]
pub struct SnapshotValueRange {
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
}

impl SnapshotValueRange {
    /// 由可缺失的下界与上界构造；没有步长。
    pub const fn new(min: Option<f64>, max: Option<f64>) -> Self {
        Self {
            min,
            max,
            step: None,
        }
    }

    /// 下界。
    pub const fn min(self) -> Option<f64> {
        self.min
    }

    /// 上界。
    pub const fn max(self) -> Option<f64> {
        self.max
    }

    /// 步长；只有正数会发布。
    pub const fn step(self) -> Option<f64> {
        self.step
    }
}

impl PartialEq for SnapshotValueRange {
    fn eq(&self, other: &Self) -> bool {
        self.min.map(f64::to_bits) == other.min.map(f64::to_bits)
            && self.max.map(f64::to_bits) == other.max.map(f64::to_bits)
            && self.step.map(f64::to_bits) == other.step.map(f64::to_bits)
    }
}

impl Eq for SnapshotValueRange {}

/// 元素关系语义：名称、描述、错误消息、控制、拥有、活动后代与锚点目标。
///
/// 关系目标来自 `labelled-by`、`described-by`、`error-message`、`controls`、
/// `owns`、`active-descendant` 与 `anchor` 语义键。目标只来自 `ElementRef` 的当前
/// 绑定，发布同一棵树里的已提交节点身份；没有字符串 id、标签或结构回退。
/// `labelled-by`、`described-by`、`controls` 与 `owns` 支持多目标有序列表。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotRelations {
    labelled_by: Vec<NodeId>,
    described_by: Vec<NodeId>,
    error_message: Option<NodeId>,
    controls: Vec<NodeId>,
    owns: Vec<NodeId>,
    active_descendant: Option<NodeId>,
    anchor: Option<NodeId>,
}

impl SnapshotRelations {
    /// 提供名称的首个目标。
    pub fn labelled_by(&self) -> Option<NodeId> {
        self.labelled_by.first().copied()
    }

    /// 提供名称的全部有序目标。
    pub fn labelled_by_all(&self) -> &[NodeId] {
        &self.labelled_by
    }

    /// 提供详细描述的首个目标。
    pub fn described_by(&self) -> Option<NodeId> {
        self.described_by.first().copied()
    }

    /// 提供详细描述的全部有序目标。
    pub fn described_by_all(&self) -> &[NodeId] {
        &self.described_by
    }

    /// 提供错误提示的目标（`aria-errormessage`）。
    pub const fn error_message(&self) -> Option<NodeId> {
        self.error_message
    }

    /// 被该控件操作的首个目标。
    pub fn controls(&self) -> Option<NodeId> {
        self.controls.first().copied()
    }

    /// 被该控件操作的全部有序目标。
    pub fn controls_all(&self) -> &[NodeId] {
        &self.controls
    }

    /// 逻辑拥有的全部有序目标（`aria-owns`）。
    pub fn owns_all(&self) -> &[NodeId] {
        &self.owns
    }

    /// 焦点停留在控件上时的活动后代目标。
    pub const fn active_descendant(&self) -> Option<NodeId> {
        self.active_descendant
    }

    /// overlay 或 popup 的锚点目标。
    pub const fn anchor(&self) -> Option<NodeId> {
        self.anchor
    }

    fn add_node(&mut self, key: AttrKey, target: NodeId) {
        match key {
            AttrKey::LabelledBy => {
                if !self.labelled_by.contains(&target) {
                    self.labelled_by.push(target);
                }
            }
            AttrKey::DescribedBy => {
                if !self.described_by.contains(&target) {
                    self.described_by.push(target);
                }
            }
            AttrKey::ErrorMessage => self.error_message = Some(target),
            AttrKey::Controls => {
                if !self.controls.contains(&target) {
                    self.controls.push(target);
                }
            }
            AttrKey::Owns => {
                if !self.owns.contains(&target) {
                    self.owns.push(target);
                }
            }
            AttrKey::ActiveDescendant => self.active_descendant = Some(target),
            AttrKey::Anchor => self.anchor = Some(target),
            _ => {}
        }
    }

    fn clear_node(&mut self, key: AttrKey) {
        match key {
            AttrKey::LabelledBy => self.labelled_by.clear(),
            AttrKey::DescribedBy => self.described_by.clear(),
            AttrKey::ErrorMessage => self.error_message = None,
            AttrKey::Controls => self.controls.clear(),
            AttrKey::Owns => self.owns.clear(),
            AttrKey::ActiveDescendant => self.active_descendant = None,
            AttrKey::Anchor => self.anchor = None,
            _ => {}
        }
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
            if let Some(edit) = element.edit() {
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
mod tests;
