use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::handle::{
    Generation, HandleError, InvalidHandle, OwnerId, RowKey, RuntimeId, SlotIndex, ViewId,
};
use crate::metrics::Counters;

/// 视图节点的种类。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewKind {
    /// 树根；恒存在，不绑定行。
    Root,
    /// 行控件；由 [`ViewTree::mount_row`] 创建并绑定一个业务键。
    Row,
}

/// 一个已提交的视图节点。
#[derive(Debug)]
pub struct ViewNode {
    /// 节点身份；与树中的键一致。
    pub id: ViewId,
    /// 创建时的槽位代际；视图槽位不复用，身份校验依赖它。
    pub generation: Generation,
    /// 节点种类。
    pub kind: ViewKind,
    /// 挂载时所属的 owner；卸载时由事务释放这个 owner。
    pub owner: OwnerId,
    /// 行控件绑定的业务键；根节点为 `None`。
    pub row: Option<RowKey>,

    /// 挂载时记录的标题长度；聚焦时把 caret 放到标题末尾。
    pub title_len: u32,
}

/// 焦点目标在显示顺序中的相邻控件。
///
/// 目标不在顺序中时不会产生意图；位于两端时对应一侧为 `None`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FocusIntent {
    /// 顺序中的下一个控件；目标在末尾时为 `None`。
    pub next: Option<ViewId>,
    /// 顺序中的上一个控件；目标在开头时为 `None`。
    pub previous: Option<ViewId>,
}

/// 控件树：已提交的视图节点、显示顺序、焦点与 caret。
///
/// 树本身不做事务：挂载、卸载与重排由 [`crate::txn::Tx`] 暂存后整体应用。
/// 视图槽位不复用，卸载后的旧 id 不会命中新节点。显示顺序只包含被显式
/// 重排的节点；[`Self::row_views`] 会补上已挂载但尚未进入顺序的节点。
pub struct ViewTree {
    runtime: RuntimeId,
    next: u32,
    nodes: BTreeMap<ViewId, ViewNode>,
    by_row: BTreeMap<RowKey, ViewId>,
    order: Vec<ViewId>,
    root: ViewId,
    focused: Option<ViewId>,
    carets: BTreeMap<ViewId, usize>,
    mounts: u64,
    unmounts: u64,
    focus_moves: u64,
    caret_ops: u64,
    geometry_epoch: u64,
}

impl ViewTree {
    /// 创建只含根节点的树；根节点由 `root_owner` 拥有，不绑定行。
    ///
    /// `runtime` 成为本树签发的全部视图身份来源。
    pub fn new(runtime: RuntimeId, root_owner: OwnerId) -> Self {
        let root = ViewId::new(
            runtime,
            crate::handle::SlotIndex::from_index(0),
            Generation::FIRST,
        );
        let mut nodes = BTreeMap::new();
        nodes.insert(
            root,
            ViewNode {
                id: root,
                generation: Generation::FIRST,
                kind: ViewKind::Root,
                owner: root_owner,
                row: None,
                title_len: 0,
            },
        );
        Self {
            runtime,
            next: 1,
            nodes,
            by_row: BTreeMap::new(),
            order: Vec::new(),
            root,
            focused: None,
            carets: BTreeMap::new(),
            mounts: 0,
            unmounts: 0,
            focus_moves: 0,
            caret_ops: 0,
            geometry_epoch: 1,
        }
    }

    /// 根视图身份；创建后即存活，只有显式卸载才会离开树。
    pub const fn root(&self) -> ViewId {
        self.root
    }

    pub(crate) const fn next_id(&self) -> u32 {
        self.next
    }

    pub(crate) fn mount_row_with_id(
        &mut self,
        id: ViewId,
        row: RowKey,
        owner: OwnerId,
        title_len: u32,
    ) -> ViewId {
        self.nodes.insert(
            id,
            ViewNode {
                id,
                generation: id.generation(),
                kind: ViewKind::Row,
                owner,
                row: Some(row),
                title_len,
            },
        );
        self.by_row.insert(row, id);
        self.mounts += 1;
        self.geometry_epoch += 1;
        id
    }

    pub(crate) const fn set_next(&mut self, next: u32) {
        self.next = next;
    }

    /// 挂载一个绑定 `row` 的行控件，返回新身份。
    ///
    /// 新节点归 `owner` 所有，`title_len` 记录标题长度用于初始 caret。
    /// 身份绑定 runtime 和槽位，退休槽位不复用；编号耗尽（达到
    /// `u32::MAX`）时返回 [`HandleError::Exhausted`]，不产生回绕身份，也不
    /// 改变树。
    pub fn mount_row(
        &mut self,
        row: RowKey,
        owner: OwnerId,
        title_len: u32,
    ) -> Result<ViewId, InvalidHandle> {
        let id = self.mint(self.next);
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| InvalidHandle::from(HandleError::Exhausted { slot: id.slot() }))?;
        Ok(self.mount_row_with_id(id, row, owner, title_len))
    }

    pub(crate) fn mint(&self, id: u32) -> ViewId {
        ViewId::new(self.runtime, SlotIndex::from_index(id), Generation::FIRST)
    }

    pub(crate) fn require(&self, view: ViewId) -> Result<(), InvalidHandle> {
        if view.runtime() != self.runtime {
            return Err(HandleError::ForeignRuntime {
                expected: self.runtime,
                found: view.runtime(),
            }
            .into());
        }
        // Slot 先定位存活节点，generation 再区分失效身份；代际不同不等于空 slot。
        match self.nodes.get(&self.mint(view.index())) {
            Some(node) if node.generation == view.generation() => Ok(()),
            Some(node) => Err(HandleError::StaleGeneration {
                slot: view.slot(),
                current: node.generation,
                handle: view.generation(),
            }
            .into()),
            None => Err(HandleError::Vacant { slot: view.slot() }.into()),
        }
    }

    /// 卸载一个视图并返回被移除的节点。
    ///
    /// 同时解除行绑定、顺序中的位置与 caret；焦点仍指向它，由调用方在
    /// 重排后决定是否接任。行本身不随控件卸载而改变。句柄无效时返回错误
    /// 且树不变。
    pub fn unmount(&mut self, view: ViewId) -> Result<Option<ViewNode>, InvalidHandle> {
        self.require(view)?;
        let node = self.nodes.remove(&view).expect("already validated");
        if let Some(row) = node.row
            && self.by_row.get(&row) == Some(&view)
        {
            self.by_row.remove(&row);
        }
        self.order.retain(|candidate| *candidate != view);
        self.carets.remove(&view);

        self.unmounts += 1;
        self.geometry_epoch += 1;
        Ok(Some(node))
    }

    /// 用 `order` 替换显示顺序。
    ///
    /// 先校验每个 id 都存活，再按输入顺序去重；未列出的存活节点不进入
    /// 顺序（可由 [`Self::row_views`] 补回）。顺序实际变化时推进
    /// [`Self::geometry_epoch`]；任一 id 无效时返回错误且顺序不变。
    pub fn reorder(&mut self, order: &[ViewId]) -> Result<(), InvalidHandle> {
        for view in order {
            self.require(*view)?;
        }
        let mut next = Vec::with_capacity(order.len());
        let mut seen = BTreeSet::new();
        for id in order {
            if self.nodes.contains_key(id) && seen.insert(*id) {
                next.push(*id);
            }
        }
        if self.order != next {
            self.order = next;
            self.geometry_epoch += 1;
        }
        Ok(())
    }

    /// 把焦点移到 `view`，并把 caret 放到它的标题末尾。
    ///
    /// 焦点已是该视图时只重写 caret。句柄无效时返回错误且焦点不变。
    pub fn focus(&mut self, view: ViewId) -> Result<(), InvalidHandle> {
        self.require(view)?;
        let node = self.nodes.get(&view).expect("already validated");
        if self.focused != Some(view) {
            self.focused = Some(view);
            self.focus_moves += 1;
        }
        let caret = node.title_len as usize;
        self.carets.insert(view, caret);
        self.caret_ops += 1;
        Ok(())
    }

    /// 设置 `view` 的 caret 偏移。
    ///
    /// 偏移不做上限校验，由调用方保证落在文本范围内；视图无效时返回错误。
    pub fn set_caret(&mut self, view: ViewId, offset: usize) -> Result<(), InvalidHandle> {
        self.require(view)?;
        self.carets.insert(view, offset);
        self.caret_ops += 1;
        Ok(())
    }

    /// 清除焦点；caret 记录保留，重新聚焦前仍可通过 [`Self::caret`] 读取。
    pub fn clear_focus(&mut self) {
        if self.focused.take().is_some() {
            self.focus_moves += 1;
        }
    }

    /// 当前焦点控件；从未聚焦或已清除时为 `None`。
    pub const fn focused(&self) -> Option<ViewId> {
        self.focused
    }

    /// `view` 的 caret 偏移；视图无效或从未设置时为 `None`。
    pub fn caret(&self, view: ViewId) -> Option<usize> {
        self.require(view).ok()?;
        self.carets.get(&view).copied()
    }

    /// `view` 在显示顺序中的相邻控件；视图无效或不在顺序中时返回 `None`。
    pub fn focus_intent_for(&self, view: ViewId) -> Option<FocusIntent> {
        self.require(view).ok()?;
        let index = self.order.iter().position(|candidate| *candidate == view)?;
        Some(FocusIntent {
            next: self.order.get(index + 1).copied(),
            previous: index
                .checked_sub(1)
                .and_then(|previous| self.order.get(previous).copied()),
        })
    }

    /// 句柄是否仍解析到当前树中的节点（runtime、槽位与代际都匹配）。
    pub fn is_live(&self, view: ViewId) -> bool {
        self.require(view).is_ok()
    }

    /// 当前显示顺序；只包含被显式重排过的存活控件，可能少于
    /// [`Self::row_views`]。
    pub fn order(&self) -> &[ViewId] {
        &self.order
    }

    /// 全部行控件及其业务键，按显示顺序排列；不在顺序中的已挂载节点按
    /// 身份顺序追加在后。
    ///
    /// 挂载可以在没有重排时提交，因此不能用 [`Self::order`] 枚举全部行控件。
    pub fn row_views(&self) -> Vec<(ViewId, RowKey)> {
        let mut rows = Vec::with_capacity(self.by_row.len());
        let mut included = BTreeSet::new();
        for id in &self.order {
            if let Some(node) = self.nodes.get(id)
                && let Some(row) = node.row
            {
                rows.push((*id, row));
                included.insert(*id);
            }
        }
        // A mount can commit without a reorder; that live node is not discarded.
        for (id, node) in &self.nodes {
            if let Some(row) = node.row
                && !included.contains(id)
            {
                rows.push((*id, row));
            }
        }
        rows
    }

    /// 当前占用 `row` 的行控件；同一业务键至多一个存活视图。
    pub fn view_of_row(&self, row: RowKey) -> Option<ViewId> {
        self.by_row.get(&row).copied()
    }

    pub(crate) fn claiming_view(&self, row: RowKey) -> Option<ViewId> {
        self.by_row.get(&row).copied()
    }

    /// 视图的节点快照；句柄无效时返回 `None`。
    pub fn node(&self, view: ViewId) -> Option<&ViewNode> {
        self.require(view).ok()?;
        self.nodes.get(&view)
    }

    /// 挂载该视图时记录的 owner；视图无效时返回 `None`。
    pub fn owner(&self, view: ViewId) -> Option<OwnerId> {
        self.node(view).map(|node| node.owner)
    }

    /// 几何结构版本：挂载、卸载或顺序实际变化时递增，供布局缓存判断失效。
    pub const fn geometry_epoch(&self) -> u64 {
        self.geometry_epoch
    }

    /// 视图树自身的计数：`mounts`/`unmounts`/`focus_moves`/`caret_ops`，
    /// 其余字段为零。
    pub fn counters(&self) -> Counters {
        Counters {
            mounts: self.mounts,
            unmounts: self.unmounts,
            focus_moves: self.focus_moves,
            caret_ops: self.caret_ops,
            ..Counters::default()
        }
    }
}

impl fmt::Debug for ViewTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ViewTree")
            .field("nodes", &self.nodes.len())
            .field("order", &self.order)
            .field("focused", &self.focused)
            .field("geometry_epoch", &self.geometry_epoch)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handle::OwnerId;

    fn tree() -> ViewTree {
        ViewTree::new(RuntimeId::allocate(), OwnerId::from_index(0))
    }

    fn key(raw: u64) -> RowKey {
        RowKey::from_raw(raw)
    }

    fn owner() -> OwnerId {
        OwnerId::from_index(0)
    }

    #[test]
    fn reorder_preserves_view_ids() {
        let mut tree = tree();
        let a = tree
            .mount_row(key(1), owner(), 1)
            .expect("mount valid view");
        let b = tree
            .mount_row(key(2), owner(), 1)
            .expect("mount valid view");
        tree.reorder(&[a, b]).expect("live views");
        let epoch = tree.geometry_epoch();

        tree.reorder(&[b, a]).expect("live views");

        assert_eq!(tree.order(), &[b, a]);
        assert_eq!(tree.counters().mounts, 2);
        assert_eq!(tree.counters().unmounts, 0);
        assert!(tree.geometry_epoch() > epoch);
    }

    #[test]
    fn a_reorder_preserves_every_generation() {
        let mut tree = tree();
        let a = tree
            .mount_row(key(1), owner(), 1)
            .expect("mount valid view");
        let b = tree
            .mount_row(key(2), owner(), 1)
            .expect("mount valid view");
        let c = tree
            .mount_row(key(3), owner(), 1)
            .expect("mount valid view");
        let generations = |tree: &ViewTree, ids: [ViewId; 3]| -> BTreeMap<ViewId, u32> {
            ids.into_iter()
                .map(|id| {
                    let node = tree.node(id).expect("mounted");
                    (id, node.generation.raw())
                })
                .collect()
        };
        let before = generations(&tree, [a, b, c]);

        tree.reorder(&[c, a, b]).expect("live views");

        assert_eq!(
            tree.order(),
            &[c, a, b],
            "the fixture must reorder for real"
        );
        assert_eq!(
            generations(&tree, [a, b, c]),
            before,
            "a reorder must not change any view generation"
        );
    }

    #[test]
    fn reorder_without_change_does_not_advance_geometry() {
        let mut tree = tree();
        let a = tree
            .mount_row(key(1), owner(), 1)
            .expect("mount valid view");
        tree.reorder(&[a]).expect("live view");
        let epoch = tree.geometry_epoch();
        tree.reorder(&[a]).expect("live view");
        assert_eq!(tree.geometry_epoch(), epoch);
    }

    #[test]
    fn focus_intent_reports_both_neighbours() {
        let mut tree = tree();
        let a = tree
            .mount_row(key(1), owner(), 1)
            .expect("mount valid view");
        let b = tree
            .mount_row(key(2), owner(), 1)
            .expect("mount valid view");
        let c = tree
            .mount_row(key(3), owner(), 1)
            .expect("mount valid view");
        tree.reorder(&[a, b, c]).expect("live views");

        let middle = tree.focus_intent_for(b).expect("mounted");
        assert_eq!(middle.next, Some(c));
        assert_eq!(middle.previous, Some(a));

        let last = tree.focus_intent_for(c).expect("mounted");
        assert_eq!(last.next, None);
        assert_eq!(last.previous, Some(b));
    }

    #[test]
    fn focus_places_caret_at_title_length() {
        let mut tree = tree();
        let a = tree
            .mount_row(key(1), owner(), 7)
            .expect("mount valid view");
        tree.focus(a).expect("live view");
        assert_eq!(tree.focused(), Some(a));
        assert_eq!(tree.caret(a), Some(7));
        assert_eq!(tree.counters().caret_ops, 1);
    }

    #[test]
    fn unmount_clears_caret_and_leaves_focus_for_the_transaction() {
        let mut tree = tree();
        let a = tree
            .mount_row(key(1), owner(), 1)
            .expect("mount valid view");
        tree.focus(a).expect("live view");
        assert!(tree.unmount(a).expect("live view").is_some());

        assert_eq!(tree.focused(), Some(a));
        assert!(!tree.is_live(a));
        assert_eq!(tree.caret(a), None);
    }

    #[test]
    fn a_reorder_preserves_each_views_owner() {
        let mut tree = tree();
        let a = tree
            .mount_row(key(1), OwnerId::from_index(1), 1)
            .expect("mount valid view");
        let b = tree
            .mount_row(key(2), OwnerId::from_index(2), 1)
            .expect("mount valid view");
        let c = tree
            .mount_row(key(3), OwnerId::from_index(3), 1)
            .expect("mount valid view");
        tree.reorder(&[a, b, c]).expect("live views");

        let owners_before: Vec<(ViewId, OwnerId)> = tree
            .row_views()
            .into_iter()
            .map(|(view, _)| (view, tree.node(view).expect("node").owner))
            .collect();

        tree.reorder(&[c, b, a]).expect("live views");

        for (view, owner) in &owners_before {
            assert_eq!(
                tree.node(*view).expect("node").owner,
                *owner,
                "a same-owner reorder must not reassign ownership"
            );
        }
        assert_eq!(tree.order(), &[c, b, a]);
    }

    #[test]
    fn a_direct_tree_rejects_an_equal_index_view_from_another_tree() {
        let mut first = tree();
        let mut second = tree();
        let foreign = first.mount_row(key(1), owner(), 3).expect("mount foreign");
        let own = second.mount_row(key(2), owner(), 5).expect("mount own");
        assert_eq!(foreign.index(), own.index());

        for result in [
            second.focus(foreign),
            second.set_caret(foreign, 1),
            second.reorder(&[foreign]),
        ] {
            assert!(matches!(
                result,
                Err(InvalidHandle {
                    reason: HandleError::ForeignRuntime { .. }
                })
            ));
        }
        assert!(matches!(
            second.unmount(foreign),
            Err(InvalidHandle {
                reason: HandleError::ForeignRuntime { .. }
            })
        ));
        assert!(second.focus_intent_for(foreign).is_none());
        assert_eq!(second.focused(), None);
        assert_eq!(second.caret(foreign), None);
        assert_eq!(second.row_views(), vec![(own, key(2))]);
    }

    #[test]
    fn a_different_generation_at_a_live_slot_is_stale_not_vacant() {
        let mut tree = tree();
        let live = tree.mount_row(key(1), owner(), 3).expect("mount live");
        let stale = ViewId::new(live.runtime(), live.slot(), live.generation().next());

        assert_eq!(
            tree.focus(stale),
            Err(InvalidHandle::from(HandleError::StaleGeneration {
                slot: live.slot(),
                current: live.generation(),
                handle: stale.generation(),
            }))
        );
        assert_eq!(tree.caret(stale), None);
        assert!(!tree.is_live(stale));
        assert!(tree.node(stale).is_none());
        assert_eq!(tree.focused(), None);
    }

    #[test]
    fn exhausted_view_allocation_does_not_wrap_or_mount() {
        let mut tree = tree();
        tree.set_next(u32::MAX);
        let before = tree.row_views();

        assert_eq!(
            tree.mount_row(key(1), owner(), 3),
            Err(InvalidHandle::from(HandleError::Exhausted {
                slot: SlotIndex::from_index(u32::MAX),
            }))
        );
        assert_eq!(tree.row_views(), before);
        assert_eq!(tree.next_id(), u32::MAX);
        assert_eq!(tree.counters().mounts, 0);
    }
}
