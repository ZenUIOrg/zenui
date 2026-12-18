//! 支持真实 CSS `calc()` / `min()` / `max()` / `clamp()` 求值的安全 Taffy 布局树。
//!
//! `taffy::TaffyTree::compute_layout_with_measure` 内置的视图把 `resolve_calc_value`
//! 硬编码为返回 `0.0`。本模块基于 `taffy` 公开的底层布局算法与 trait 家族提供同形状的
//! 安全容器 [`CalcTaffyTree`]，用零 `unsafe` 的无出处对齐标签指针（`without_provenance`）
//! 索引树内去重的 [`CalcArena`]，从而在 flexbox / grid / block / leaf 全部路径上真实求值
//! 百分比混合数学表达式，同时保持增量 `Cache` 行为与代际 `NodeId` 安全检查。

use std::collections::HashMap;
use std::ptr;

use taffy::compute::BlockContext;
use taffy::geometry::Size;
use taffy::prelude::{AvailableSpace, Display, Layout, NodeId, Style};
use taffy::style::{ContainingBlockClaims, Direction as TaffyDirection};
use taffy::tree::traits::CacheTree;
use taffy::tree::{
    Cache, ClearState, DetailedLayoutInfo, LayoutBlockContainer, LayoutContainingBlock,
    LayoutFlexboxContainer, LayoutGridContainer, LayoutPartialTree, OofPositioningArea, RoundTree,
    TaffyError, TaffyResult, TraversePartialTree, TraverseTree,
};
use taffy::{
    DetailedGridInfo, LayoutInput, LayoutOutput, RunMode, compute_block_layout,
    compute_cached_layout, compute_flexbox_layout, compute_grid_layout, compute_hidden_layout,
    compute_oof_layout, compute_oof_layout_for_area, compute_root_layout, round_layout,
};
use zenui_style::cascade::{FixedPercent, FixedPx, MathLengthId};

/// 树内驻留的一条百分比混合数学表达式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CalcEntry {
    /// 线性 `calc(px + percent%)`。
    Linear {
        /// 像素分量原始定点值。
        px_raw: i32,
        /// 百分比分量原始定点值（100% = 1_000_000）。
        percent_raw: i32,
    },
    /// 任意延迟数学表达式（`calc`/`min`/`max`/`clamp`）。
    Math(MathLengthId),
}

/// 每棵保留布局树拥有的 `calc()` 驻留表：去重保证相同表达式得到同一标签指针，
/// 避免 `Style::eq` 误判样式变化而引发多余重排。
#[derive(Clone, Debug, Default)]
pub(crate) struct CalcArena {
    entries: Vec<CalcEntry>,
    index: HashMap<CalcEntry, usize>,
}

impl CalcArena {
    /// 返回当前已驻留的数学长度条目数量，供保留布局在增量更新后检查是否需全量重建以回收旧条目。
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// 驻留一条数学长度并返回供 `taffy::*::calc` 使用的 8 字节对齐非零不透明句柄。
    pub(crate) fn intern(&mut self, entry: CalcEntry) -> *const () {
        let idx = if let Some(&existing) = self.index.get(&entry) {
            existing
        } else {
            let next = self.entries.len();
            self.entries.push(entry);
            self.index.insert(entry, next);
            next
        };
        // Taffy 要求 calc 句柄非零且低 3 位为 0（用于 CompactLength 内部 tag）；
        // `without_provenance` 为 100% 安全 Rust，无需裸指针解引用。
        ptr::without_provenance::<()>((idx + 1) << 3)
    }

    /// 在给定百分比参照基数（逻辑像素）下求值不透明 calc 句柄。
    pub(crate) fn resolve(&self, val: *const (), basis: f32) -> f32 {
        let raw = val as usize;
        let Some(idx) = (raw >> 3).checked_sub(1) else {
            return 0.0;
        };
        let Some(&entry) = self.entries.get(idx) else {
            return 0.0;
        };
        let result = match entry {
            CalcEntry::Linear {
                px_raw,
                percent_raw,
            } => {
                let px = FixedPx::from_raw(px_raw).to_f32_px();
                let pct = FixedPercent::from_raw(percent_raw).to_f32_ratio();
                px + pct * basis
            }
            CalcEntry::Math(id) => id.resolve_px(basis),
        };
        if result.is_finite() { result } else { 0.0 }
    }
}

/// 对 `items` 中参与流内排序的槽位按 `order` 稳定重排，同时把不参与流内排序的项
/// （`None`，如 `absolute`/`fixed`、`display: none` 或 `<overlay>`）钉在原 DOM 槽位不动。
///
/// 流内子项已呈单调非降序时返回 `None`（零分配、零冗余重排），由 `CalcTaffyTree` 与
/// `stacking::build_paint_order` 单源共用。
pub(crate) fn reorder_in_flow_slots<T: Copy>(
    items: &[T],
    in_flow_order: impl Fn(T) -> Option<i32>,
) -> Option<Vec<T>> {
    let mut in_flow: Vec<(usize, i32, T)> = Vec::new();
    for (idx, &item) in items.iter().enumerate() {
        if let Some(order) = in_flow_order(item) {
            in_flow.push((idx, order, item));
        }
    }
    if in_flow.windows(2).all(|w| w[0].1 <= w[1].1) {
        return None;
    }
    let slots: Vec<usize> = in_flow.iter().map(|&(idx, _, _)| idx).collect();
    in_flow.sort_by_key(|&(_, order, _)| order);
    let mut out = items.to_vec();
    for (slot_idx, (_, _, item)) in slots.into_iter().zip(in_flow) {
        out[slot_idx] = item;
    }
    Some(out)
}

struct NodeSlot<NodeContext> {
    generation: u32,
    live: bool,
    style: Style,
    order: i32,
    children: Vec<NodeId>,
    /// Flex/Grid 容器在存在需要重排的流内 `order` 子项时的稳定重排视图；为空时直接借用 `children`（零分配）。
    ordered_children: Option<Vec<NodeId>>,
    hoisted_children: Vec<NodeId>,
    /// 当前托管本节点的包含块（与包含块的 `hoisted_children` 互为双射，防止隐藏/删除留下悬空 `NodeId`）。
    hoisted_by: Option<NodeId>,
    parent: Option<NodeId>,
    unrounded_layout: Layout,
    final_layout: Layout,
    detailed_layout_info: DetailedLayoutInfo,
    cache: Cache,
    last_fixed_icb: Option<(Size<f32>, TaffyDirection)>,
    context: Option<NodeContext>,
}

/// 支持真实 `calc()` 求值与 Taffy 增量缓存的布局树。
pub(crate) struct CalcTaffyTree<NodeContext = ()> {
    slots: Vec<NodeSlot<NodeContext>>,
    free: Vec<usize>,
    calcs: CalcArena,
}

impl<NodeContext> Default for CalcTaffyTree<NodeContext> {
    fn default() -> Self {
        Self::new()
    }
}

impl<NodeContext> CalcTaffyTree<NodeContext> {
    /// 创建空布局树。
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            calcs: CalcArena::default(),
        }
    }

    /// 可变访问本树的 `calc()` 驻留表，用于在构建 `Style` 时驻留数学长度。
    pub(crate) fn calcs_mut(&mut self) -> &mut CalcArena {
        &mut self.calcs
    }

    /// 当前 `calc()` 驻留表条目数量。
    pub(crate) fn calc_arena_len(&self) -> usize {
        self.calcs.len()
    }

    fn detach_from_parent(&mut self, child: NodeId, new_parent: NodeId) {
        let Some(child_idx) = self.slot_index(child) else {
            return;
        };
        if let Some(prev_parent) = self.slots[child_idx].parent
            && prev_parent != new_parent
            && let Some(prev_idx) = self.slot_index(prev_parent)
        {
            self.slots[prev_idx].children.retain(|&c| c != child);
            self.refresh_ordered_children(prev_idx);
            self.mark_dirty_idx(prev_idx);
        }
    }

    fn encode_id(index: usize, generation: u32) -> NodeId {
        NodeId::new(((u64::from(generation)) << 32) | (index as u64))
    }

    fn slot_index(&self, id: NodeId) -> Option<usize> {
        let raw = u64::from(id);
        let index = (raw & 0xFFFF_FFFF) as usize;
        let generation = (raw >> 32) as u32;
        self.slots
            .get(index)
            .filter(|slot| slot.live && slot.generation == generation)
            .map(|_| index)
    }

    fn slot(&self, id: NodeId) -> TaffyResult<&NodeSlot<NodeContext>> {
        let idx = self
            .slot_index(id)
            .ok_or(TaffyError::InvalidInputNode(id))?;
        Ok(&self.slots[idx])
    }

    fn alloc_slot(&mut self, style: Style, context: Option<NodeContext>) -> NodeId {
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index];
            slot.generation = slot.generation.wrapping_add(1).max(1);
            slot.live = true;
            slot.style = style;
            slot.order = 0;
            slot.children.clear();
            slot.ordered_children = None;
            slot.hoisted_children.clear();
            slot.hoisted_by = None;
            slot.parent = None;
            slot.unrounded_layout = Layout::new();
            slot.final_layout = Layout::new();
            slot.detailed_layout_info = DetailedLayoutInfo::None;
            slot.cache = Cache::new();
            slot.last_fixed_icb = None;
            slot.context = context;
            Self::encode_id(index, slot.generation)
        } else {
            let index = self.slots.len();
            let generation = 1;
            self.slots.push(NodeSlot {
                generation,
                live: true,
                style,
                order: 0,
                children: Vec::new(),
                ordered_children: None,
                hoisted_children: Vec::new(),
                hoisted_by: None,
                parent: None,
                unrounded_layout: Layout::new(),
                final_layout: Layout::new(),
                detailed_layout_info: DetailedLayoutInfo::None,
                cache: Cache::new(),
                last_fixed_icb: None,
                context,
            });
            Self::encode_id(index, generation)
        }
    }

    fn clear_hoisted_children_idx(&mut self, cb_idx: usize) {
        let cb_id = Self::encode_id(cb_idx, self.slots[cb_idx].generation);
        let prev = std::mem::take(&mut self.slots[cb_idx].hoisted_children);
        for child in prev {
            if let Some(child_idx) = self.slot_index(child)
                && self.slots[child_idx].hoisted_by == Some(cb_id)
            {
                self.slots[child_idx].hoisted_by = None;
            }
        }
    }

    fn detach_hoisted_idx(&mut self, child_idx: usize) {
        let child_id = Self::encode_id(child_idx, self.slots[child_idx].generation);
        if let Some(old_cb) = self.slots[child_idx].hoisted_by.take()
            && let Some(old_cb_idx) = self.slot_index(old_cb)
        {
            self.slots[old_cb_idx]
                .hoisted_children
                .retain(|&c| c != child_id);
            if self.slots[child_idx].parent.is_none() {
                self.mark_dirty_idx(old_cb_idx);
            }
        }
    }

    fn add_hoisted_children_idx(&mut self, cb_idx: usize, hoisted: &[NodeId]) {
        let cb_id = Self::encode_id(cb_idx, self.slots[cb_idx].generation);
        for &child in hoisted {
            let Some(child_idx) = self.slot_index(child) else {
                continue;
            };
            if let Some(old_cb) = self.slots[child_idx].hoisted_by
                && old_cb != cb_id
                && let Some(old_cb_idx) = self.slot_index(old_cb)
            {
                self.slots[old_cb_idx]
                    .hoisted_children
                    .retain(|&c| c != child);
            }
            self.slots[child_idx].hoisted_by = Some(cb_id);
            if !self.slots[cb_idx].hoisted_children.contains(&child) {
                self.slots[cb_idx].hoisted_children.push(child);
            }
        }
    }

    /// 参与 Flex/Grid 流内 `order` 重排的有效排序键；脱离文档流或 `display: none` 节点返回 `None`。
    fn in_flow_order_of_id(&self, node: NodeId) -> Option<i32> {
        let idx = self.slot_index(node)?;
        let slot = &self.slots[idx];
        if slot.style.position.is_out_of_flow() || slot.style.display == Display::None {
            None
        } else {
            Some(slot.order)
        }
    }

    fn refresh_ordered_children(&mut self, parent_idx: usize) -> bool {
        let reorderable = matches!(
            self.slots[parent_idx].style.display,
            Display::Flex | Display::Grid
        );
        let next = if reorderable {
            reorder_in_flow_slots(&self.slots[parent_idx].children, |child| {
                self.in_flow_order_of_id(child)
            })
        } else {
            None
        };
        if self.slots[parent_idx].ordered_children == next {
            false
        } else {
            self.slots[parent_idx].ordered_children = next;
            true
        }
    }

    /// 创建叶节点。
    pub(crate) fn new_leaf(&mut self, style: Style) -> TaffyResult<NodeId> {
        Ok(self.alloc_slot(style, None))
    }

    /// 创建带测量上下文的叶节点。
    pub(crate) fn new_leaf_with_context(
        &mut self,
        style: Style,
        context: NodeContext,
    ) -> TaffyResult<NodeId> {
        Ok(self.alloc_slot(style, Some(context)))
    }

    /// 创建容器节点并挂载给定子列表。
    pub(crate) fn new_with_children(
        &mut self,
        style: Style,
        children: &[NodeId],
    ) -> TaffyResult<NodeId> {
        for &child in children {
            if self.slot_index(child).is_none() {
                return Err(TaffyError::InvalidChildNode(child));
            }
        }
        let id = self.alloc_slot(style, None);
        let idx = self.slot_index(id).expect("allocated slot is live");
        for &child in children {
            self.detach_from_parent(child, id);
        }
        self.slots[idx].children.extend_from_slice(children);
        for &child in children {
            if let Some(child_idx) = self.slot_index(child) {
                self.slots[child_idx].parent = Some(id);
            }
        }
        self.refresh_ordered_children(idx);
        Ok(id)
    }

    /// 读取节点样式。
    pub(crate) fn style(&self, node: NodeId) -> TaffyResult<&Style> {
        Ok(&self.slot(node)?.style)
    }

    /// 替换节点样式并沿祖先链清空布局缓存。
    pub(crate) fn set_style(&mut self, node: NodeId, style: Style) -> TaffyResult<()> {
        let idx = self
            .slot_index(node)
            .ok_or(TaffyError::InvalidInputNode(node))?;
        let was_oof = self.slots[idx].style.position.is_out_of_flow();
        let was_none = self.slots[idx].style.display == Display::None;
        let is_oof = style.position.is_out_of_flow();
        let is_none = style.display == Display::None;
        let was_participating = !was_oof && !was_none;
        let is_participating = !is_oof && !is_none;
        self.slots[idx].style = style;
        if is_none {
            self.clear_hoisted_children_idx(idx);
            self.detach_hoisted_idx(idx);
        } else if was_oof && !is_oof {
            self.detach_hoisted_idx(idx);
        }
        self.refresh_ordered_children(idx);
        if was_participating != is_participating
            && let Some(parent) = self.slots[idx].parent
            && let Some(parent_idx) = self.slot_index(parent)
        {
            self.refresh_ordered_children(parent_idx);
        }
        self.mark_dirty_idx(idx);
        Ok(())
    }

    /// 设置节点的 CSS `order`（仅 Flex/Grid 父容器按流内 `(order, DOM 顺序)` 稳定重排）；
    /// 仅当父容器的实际有效子序发生变化时标脏并返回 `Ok(true)`。
    pub(crate) fn set_order(&mut self, node: NodeId, order: i32) -> TaffyResult<bool> {
        let idx = self
            .slot_index(node)
            .ok_or(TaffyError::InvalidInputNode(node))?;
        if self.slots[idx].order == order {
            return Ok(false);
        }
        self.slots[idx].order = order;
        let reordered = if let Some(parent) = self.slots[idx].parent
            && let Some(parent_idx) = self.slot_index(parent)
        {
            let changed = self.refresh_ordered_children(parent_idx);
            if changed {
                self.mark_dirty_idx(parent_idx);
            }
            changed
        } else {
            false
        };
        Ok(reordered)
    }

    /// 读取用于布局与绘制的子节点序列（Flex/Grid 容器含非零 `order` 时按稳定重排序，否则为 DOM 序）。
    pub(crate) fn layout_children(&self, node: NodeId) -> TaffyResult<&[NodeId]> {
        let slot = self.slot(node)?;
        Ok(slot.ordered_children.as_deref().unwrap_or(&slot.children))
    }

    /// 读取节点上下文。
    pub(crate) fn get_node_context(&self, node: NodeId) -> Option<&NodeContext> {
        let idx = self.slot_index(node)?;
        self.slots[idx].context.as_ref()
    }

    /// 替换节点上下文并沿祖先链清空布局缓存。
    pub(crate) fn set_node_context(
        &mut self,
        node: NodeId,
        context: Option<NodeContext>,
    ) -> TaffyResult<()> {
        let idx = self
            .slot_index(node)
            .ok_or(TaffyError::InvalidInputNode(node))?;
        self.slots[idx].context = context;
        self.mark_dirty_idx(idx);
        Ok(())
    }

    /// 读取节点父级。
    pub(crate) fn parent(&self, node: NodeId) -> Option<NodeId> {
        let idx = self.slot_index(node)?;
        self.slots[idx].parent
    }

    /// 读取节点直接子列表副本。
    pub(crate) fn children(&self, node: NodeId) -> TaffyResult<Vec<NodeId>> {
        Ok(self.slot(node)?.children.clone())
    }

    /// 读取该包含块托管的绝对定位后代列表。
    pub(crate) fn hoisted_children(&self, node: NodeId) -> TaffyResult<&[NodeId]> {
        Ok(&self.slot(node)?.hoisted_children)
    }

    /// 替换容器的子节点列表。
    pub(crate) fn set_children(&mut self, node: NodeId, children: &[NodeId]) -> TaffyResult<()> {
        let idx = self
            .slot_index(node)
            .ok_or(TaffyError::InvalidParentNode(node))?;
        for &child in children {
            if self.slot_index(child).is_none() {
                return Err(TaffyError::InvalidChildNode(child));
            }
        }
        let old = std::mem::take(&mut self.slots[idx].children);
        for &old_child in &old {
            if let Some(child_idx) = self.slot_index(old_child)
                && self.slots[child_idx].parent == Some(node)
            {
                self.slots[child_idx].parent = None;
            }
        }
        for &child in children {
            self.detach_from_parent(child, node);
        }
        self.slots[idx].children.extend_from_slice(children);
        for &child in children {
            if let Some(child_idx) = self.slot_index(child) {
                self.slots[child_idx].parent = Some(node);
            }
        }
        for old_child in old {
            if let Some(child_idx) = self.slot_index(old_child)
                && self.slots[child_idx].parent.is_none()
            {
                self.detach_hoisted_idx(child_idx);
            }
        }
        self.refresh_ordered_children(idx);
        self.mark_dirty_idx(idx);
        Ok(())
    }

    /// 移除节点并从其父节点与子节点解绑。
    pub(crate) fn remove(&mut self, node: NodeId) -> TaffyResult<NodeId> {
        let idx = self
            .slot_index(node)
            .ok_or(TaffyError::InvalidInputNode(node))?;
        if let Some(parent) = self.slots[idx].parent.take()
            && let Some(parent_idx) = self.slot_index(parent)
        {
            self.slots[parent_idx].children.retain(|&c| c != node);
            self.refresh_ordered_children(parent_idx);
            self.mark_dirty_idx(parent_idx);
        }
        self.detach_hoisted_idx(idx);
        self.clear_hoisted_children_idx(idx);
        let children = std::mem::take(&mut self.slots[idx].children);
        self.slots[idx].ordered_children = None;
        for child in children {
            if let Some(child_idx) = self.slot_index(child)
                && self.slots[child_idx].parent == Some(node)
            {
                self.slots[child_idx].parent = None;
            }
        }
        self.slots[idx].context = None;
        self.slots[idx].live = false;
        self.free.push(idx);
        Ok(node)
    }

    /// 读取最终取整后的节点布局结果。
    pub(crate) fn layout(&self, node: NodeId) -> TaffyResult<&Layout> {
        Ok(&self.slot(node)?.final_layout)
    }

    fn mark_dirty_idx(&mut self, mut idx: usize) {
        loop {
            match self.slots[idx].cache.clear() {
                ClearState::AlreadyEmpty => break,
                ClearState::Cleared => {
                    let Some(parent) = self.slots[idx].parent else {
                        break;
                    };
                    let Some(parent_idx) = self.slot_index(parent) else {
                        break;
                    };
                    idx = parent_idx;
                }
            }
        }
    }

    /// 以带真实 `calc()` 求值的视图运行完整布局与像素取整（单测辅助）。
    #[cfg(test)]
    pub(crate) fn compute_layout_with_measure<MeasureFn>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        measure_function: MeasureFn,
    ) -> TaffyResult<()>
    where
        MeasureFn: FnMut(
            LayoutInput,
            NodeId,
            Option<&mut NodeContext>,
            &Style,
            &CalcArena,
        ) -> LayoutOutput,
    {
        self.compute_layout_inner(root, available_space, None, measure_function)
    }

    /// 以显式视口尺寸与方向作为 `position: fixed` 初始包含块运行页面根或独立 overlay 布局与像素取整。
    ///
    /// 页面根按 `AvailableSpace::MaxContent` 允许文档纵向超出视口以支持整页滚动；
    /// 单独传入 `(fixed_icb, fixed_icb_direction)` 使 `position: fixed` 始终相对视口宽高与方向
    /// （而非文档总高或 overlay 的 grid/overflow/direction）定位。
    pub(crate) fn compute_layout_with_viewport<MeasureFn>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        fixed_icb: Size<f32>,
        fixed_icb_direction: TaffyDirection,
        measure_function: MeasureFn,
    ) -> TaffyResult<()>
    where
        MeasureFn: FnMut(
            LayoutInput,
            NodeId,
            Option<&mut NodeContext>,
            &Style,
            &CalcArena,
        ) -> LayoutOutput,
    {
        self.compute_layout_inner(
            root,
            available_space,
            Some((fixed_icb, fixed_icb_direction)),
            measure_function,
        )
    }

    fn compute_layout_inner<MeasureFn>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        fixed_icb: Option<(Size<f32>, TaffyDirection)>,
        measure_function: MeasureFn,
    ) -> TaffyResult<()>
    where
        MeasureFn: FnMut(
            LayoutInput,
            NodeId,
            Option<&mut NodeContext>,
            &Style,
            &CalcArena,
        ) -> LayoutOutput,
    {
        let root_idx = self
            .slot_index(root)
            .ok_or(TaffyError::InvalidInputNode(root))?;
        if let Some(icb) = fixed_icb
            && self.slots[root_idx].last_fixed_icb != Some(icb)
        {
            self.mark_dirty_idx(root_idx);
            self.slots[root_idx].last_fixed_icb = Some(icb);
        }
        let mut view = CalcTaffyView {
            tree: self,
            root_id: fixed_icb.map(|_| root),
            root_available_space: available_space,
            fixed_icb: fixed_icb.map(|(size, _)| size),
            fixed_icb_direction: fixed_icb.map_or(TaffyDirection::Ltr, |(_, dir)| dir),
            in_fixed_icb_pass: false,
            fixed_icb_style: Style::DEFAULT,
            measure_function,
        };
        compute_root_layout(&mut view, root, available_space);
        round_layout(&mut view, root);
        Ok(())
    }
}

struct CalcTaffyView<'a, NodeContext, MeasureFn> {
    tree: &'a mut CalcTaffyTree<NodeContext>,
    root_id: Option<NodeId>,
    root_available_space: Size<AvailableSpace>,
    fixed_icb: Option<Size<f32>>,
    fixed_icb_direction: TaffyDirection,
    in_fixed_icb_pass: bool,
    fixed_icb_style: Style,
    measure_function: MeasureFn,
}

impl<NodeContext, MeasureFn> CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    fn slot_idx(&self, id: NodeId) -> usize {
        self.tree
            .slot_index(id)
            .expect("layout pass only visits live nodes")
    }

    fn compute_child_layout_inner(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        if inputs.run_mode == RunMode::PerformHiddenLayout {
            let idx = self.slot_idx(node_id);
            self.tree.clear_hoisted_children_idx(idx);
            self.tree.detach_hoisted_idx(idx);
            self.tree.slots[idx].final_layout = Layout::with_order(0);
            return compute_hidden_layout(self, node_id);
        }
        compute_cached_layout(self, node_id, inputs, |view, node_id, inputs| {
            let idx = view.slot_idx(node_id);
            let display_mode = view.tree.slots[idx].style.display;
            let has_children = !view.tree.slots[idx].children.is_empty();
            let mut output = match (display_mode, has_children) {
                (Display::None, _) => {
                    view.tree.clear_hoisted_children_idx(idx);
                    view.tree.detach_hoisted_idx(idx);
                    compute_hidden_layout(view, node_id)
                }
                (Display::Block, true) => compute_block_layout(view, node_id, inputs, block_ctx),
                (Display::FlowRoot, true) => compute_block_layout(view, node_id, inputs, None),
                (Display::Flex, true) => compute_flexbox_layout(view, node_id, inputs),
                (Display::Grid, true) => compute_grid_layout(view, node_id, inputs),
                (_, false) => {
                    if inputs.run_mode == RunMode::PerformLayout {
                        view.tree.clear_hoisted_children_idx(idx);
                    }
                    let slot = &mut view.tree.slots[idx];
                    (view.measure_function)(
                        inputs,
                        node_id,
                        slot.context.as_mut(),
                        &slot.style,
                        &view.tree.calcs,
                    )
                }
            };
            if inputs.run_mode == RunMode::PerformLayout {
                compute_oof_layout(view, node_id, &mut output);
                if Some(node_id) == view.root_id
                    && let Some(icb) = view.fixed_icb
                    && !output.oof_candidates.is_empty()
                {
                    // 根节点的 `position: fixed` 候选始终相对视口 ICB（独立于根自身 grid/overflow/direction）
                    // 定位，`position: absolute` 候选仍按根可用区/内容区定位；循环交错清扫确保 `absolute`
                    // 子树中浮出的 `fixed` 后代同样落到视口 ICB，而不被 `compute_root_layout` 接管。
                    let direction = view.tree.slots[view.slot_idx(node_id)].style.direction;
                    let fallback = output.oof_positioning_area.unwrap_or(OofPositioningArea {
                        size: output.size,
                        offset: taffy::Point::ZERO,
                    });
                    let icb_opts = view.root_available_space.into_options();
                    let abs_area = OofPositioningArea {
                        size: Size {
                            width: icb_opts.width.unwrap_or(fallback.size.width),
                            height: icb_opts.height.unwrap_or(fallback.size.height),
                        },
                        offset: fallback.offset,
                    };
                    let fixed_area = OofPositioningArea {
                        size: icb,
                        offset: taffy::Point::ZERO,
                    };
                    let mut candidates = output.oof_candidates.take();
                    while !candidates.is_empty() {
                        view.in_fixed_icb_pass = true;
                        let fixed_res = compute_oof_layout_for_area(
                            view,
                            node_id,
                            candidates.as_slice(),
                            fixed_area,
                            view.fixed_icb_direction,
                            ContainingBlockClaims {
                                absolute: false,
                                fixed: true,
                            },
                        );
                        view.in_fixed_icb_pass = false;
                        view.add_hoisted_children(node_id, &fixed_res.hoisted);
                        if fixed_res.unclaimed.is_empty() {
                            break;
                        }
                        let abs_res = compute_oof_layout_for_area(
                            view,
                            node_id,
                            fixed_res.unclaimed.as_slice(),
                            abs_area,
                            direction,
                            ContainingBlockClaims {
                                absolute: true,
                                fixed: false,
                            },
                        );
                        view.add_hoisted_children(node_id, &abs_res.hoisted);
                        candidates = abs_res.unclaimed;
                    }
                }
            }
            output
        })
    }
}

impl<NodeContext, MeasureFn> TraversePartialTree for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    type ChildIter<'a>
        = std::iter::Copied<std::slice::Iter<'a, NodeId>>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_> {
        let idx = self.slot_idx(parent_node_id);
        let slot = &self.tree.slots[idx];
        slot.ordered_children
            .as_deref()
            .unwrap_or(&slot.children)
            .iter()
            .copied()
    }

    fn child_count(&self, parent_node_id: NodeId) -> usize {
        let idx = self.slot_idx(parent_node_id);
        let slot = &self.tree.slots[idx];
        slot.ordered_children
            .as_deref()
            .unwrap_or(&slot.children)
            .len()
    }

    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId {
        let idx = self.slot_idx(parent_node_id);
        let slot = &self.tree.slots[idx];
        slot.ordered_children.as_deref().unwrap_or(&slot.children)[child_index]
    }
}

impl<NodeContext, MeasureFn> TraverseTree for CalcTaffyView<'_, NodeContext, MeasureFn> where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput
{
}

impl<NodeContext, MeasureFn> LayoutPartialTree for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;

    type CustomIdent = String;

    fn get_core_container_style(&self, node_id: NodeId) -> Self::CoreContainerStyle<'_> {
        if self.in_fixed_icb_pass && Some(node_id) == self.root_id {
            return &self.fixed_icb_style;
        }
        let idx = self.slot_idx(node_id);
        &self.tree.slots[idx].style
    }

    fn set_unrounded_layout(&mut self, node_id: NodeId, layout: &Layout) {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].unrounded_layout = *layout;
    }

    fn resolve_calc_value(&self, val: *const (), basis: f32) -> f32 {
        self.tree.calcs.resolve(val, basis)
    }

    fn compute_child_layout(&mut self, node_id: NodeId, inputs: LayoutInput) -> LayoutOutput {
        self.compute_child_layout_inner(node_id, inputs, None)
    }
}

impl<NodeContext, MeasureFn> LayoutContainingBlock for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    type OofItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_oof_item_style(&self, node_id: NodeId) -> Self::OofItemStyle<'_> {
        let idx = self.slot_idx(node_id);
        &self.tree.slots[idx].style
    }

    fn clear_hoisted_children(&mut self, node_id: NodeId) {
        let idx = self.slot_idx(node_id);
        self.tree.clear_hoisted_children_idx(idx);
    }

    fn add_hoisted_children(&mut self, node_id: NodeId, hoisted: &[NodeId]) {
        let idx = self.slot_idx(node_id);
        self.tree.add_hoisted_children_idx(idx, hoisted);
    }

    fn get_detailed_layout_info(&self, node_id: NodeId) -> &DetailedLayoutInfo {
        if self.in_fixed_icb_pass && Some(node_id) == self.root_id {
            return &DetailedLayoutInfo::None;
        }
        let idx = self.slot_idx(node_id);
        &self.tree.slots[idx].detailed_layout_info
    }
}

impl<NodeContext, MeasureFn> CacheTree for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    fn cache_get(&mut self, node_id: NodeId, input: &LayoutInput) -> Option<LayoutOutput> {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].cache.get(input)
    }

    fn cache_store(&mut self, node_id: NodeId, input: &LayoutInput, layout_output: LayoutOutput) {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].cache.store(input, layout_output);
    }

    fn cache_clear(&mut self, node_id: NodeId) {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].cache.clear();
    }
}

impl<NodeContext, MeasureFn> LayoutBlockContainer for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    type BlockContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_block_container_style(&self, node_id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.get_core_container_style(node_id)
    }

    fn get_block_child_style(&self, child_node_id: NodeId) -> Self::BlockItemStyle<'_> {
        self.get_core_container_style(child_node_id)
    }

    fn compute_block_child_layout(
        &mut self,
        node_id: NodeId,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        self.compute_child_layout_inner(node_id, inputs, block_ctx)
    }
}

impl<NodeContext, MeasureFn> LayoutFlexboxContainer for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node_id: NodeId) -> Self::FlexboxContainerStyle<'_> {
        let idx = self.slot_idx(node_id);
        &self.tree.slots[idx].style
    }

    fn get_flexbox_child_style(&self, child_node_id: NodeId) -> Self::FlexboxItemStyle<'_> {
        let idx = self.slot_idx(child_node_id);
        &self.tree.slots[idx].style
    }
}

impl<NodeContext, MeasureFn> LayoutGridContainer for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    type GridContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: NodeId) -> Self::GridContainerStyle<'_> {
        let idx = self.slot_idx(node_id);
        &self.tree.slots[idx].style
    }

    fn get_grid_child_style(&self, child_node_id: NodeId) -> Self::GridItemStyle<'_> {
        let idx = self.slot_idx(child_node_id);
        &self.tree.slots[idx].style
    }

    fn set_detailed_grid_info(&mut self, node_id: NodeId, detailed_grid_info: DetailedGridInfo) {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].detailed_layout_info =
            DetailedLayoutInfo::Grid(Box::new(detailed_grid_info));
    }
}

impl<NodeContext, MeasureFn> RoundTree for CalcTaffyView<'_, NodeContext, MeasureFn>
where
    MeasureFn:
        FnMut(LayoutInput, NodeId, Option<&mut NodeContext>, &Style, &CalcArena) -> LayoutOutput,
{
    fn get_unrounded_layout(&self, node: NodeId) -> Layout {
        let idx = self.slot_idx(node);
        self.tree.slots[idx].unrounded_layout
    }

    fn set_final_layout(&mut self, node_id: NodeId, layout: &Layout) {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].final_layout = *layout;
    }

    fn is_out_of_flow(&self, node_id: NodeId) -> bool {
        let idx = self.slot_idx(node_id);
        let slot = &self.tree.slots[idx];
        slot.style.position.is_out_of_flow() && slot.style.display != Display::None
    }

    fn hoisted_child_count(&self, node_id: NodeId) -> usize {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].hoisted_children.len()
    }

    fn get_hoisted_child_id(&self, node_id: NodeId, index: usize) -> NodeId {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx].hoisted_children[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reparenting_via_set_children_and_new_with_children_detaches_from_old_parent() {
        let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
        let child = tree.new_leaf(Style::default()).expect("child");
        let p1 = tree
            .new_with_children(Style::default(), &[child])
            .expect("p1");
        assert_eq!(tree.parent(child), Some(p1));
        assert_eq!(tree.children(p1).expect("p1 children"), vec![child]);

        let p2 = tree.new_leaf(Style::default()).expect("p2");
        tree.set_children(p2, &[child]).expect("move to p2");
        assert_eq!(tree.parent(child), Some(p2));
        assert!(
            tree.children(p1).expect("p1 detached").is_empty(),
            "old parent must no longer retain moved child"
        );
        assert_eq!(tree.children(p2).expect("p2 children"), vec![child]);

        let p3 = tree
            .new_with_children(Style::default(), &[child])
            .expect("p3");
        assert_eq!(tree.parent(child), Some(p3));
        assert!(
            tree.children(p2).expect("p2 detached").is_empty(),
            "new_with_children must detach child from previous parent"
        );
        assert_eq!(tree.children(p3).expect("p3 children"), vec![child]);
    }

    #[test]
    fn css_order_reorders_flex_and_grid_stably_and_ignores_block() {
        use taffy::prelude::{FlexDirection, length};

        let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
        let make_box = |tree: &mut CalcTaffyTree<()>, w: f32| {
            tree.new_leaf(Style {
                size: Size {
                    width: length(w),
                    height: length(20.0),
                },
                ..Style::default()
            })
            .expect("leaf")
        };
        let a = make_box(&mut tree, 30.0);
        let b = make_box(&mut tree, 40.0);
        let c = make_box(&mut tree, 50.0);
        let flex = tree
            .new_with_children(
                Style {
                    display: Display::Flex,
                    flex_direction: FlexDirection::Row,
                    size: Size {
                        width: length(200.0),
                        height: length(40.0),
                    },
                    ..Style::default()
                },
                &[a, b, c],
            )
            .expect("flex");
        tree.set_order(a, 2).expect("order a");
        tree.set_order(b, -1).expect("order b");
        tree.set_order(c, 2).expect("order c");

        // DOM order stays [a, b, c]; layout order is stable-sorted [b (-1), a (2), c (2)].
        assert_eq!(tree.children(flex).unwrap(), vec![a, b, c]);
        assert_eq!(tree.layout_children(flex).unwrap(), vec![b, a, c]);

        tree.compute_layout_with_measure(
            flex,
            Size {
                width: AvailableSpace::Definite(200.0),
                height: AvailableSpace::Definite(40.0),
            },
            |inputs, _, _, style, calcs| {
                taffy::compute_leaf_layout(
                    inputs,
                    style,
                    |val, basis| calcs.resolve(val, basis),
                    |_, _| Size::ZERO,
                )
            },
        )
        .expect("layout");
        assert_eq!(tree.layout(b).unwrap().location.x, 0.0);
        assert_eq!(tree.layout(a).unwrap().location.x, 40.0);
        assert_eq!(tree.layout(c).unwrap().location.x, 70.0);

        // Changing container to Block ignores `order` and uses DOM order [a, b, c].
        tree.set_style(
            flex,
            Style {
                display: Display::Block,
                size: Size {
                    width: length(200.0),
                    height: length(100.0),
                },
                ..Style::default()
            },
        )
        .expect("set block");
        assert_eq!(tree.layout_children(flex).unwrap(), vec![a, b, c]);
    }

    #[test]
    fn compute_layout_with_viewport_positions_fixed_against_icb_even_inside_absolute() {
        use taffy::prelude::{Position, auto, length};

        let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
        let fixed_direct = tree
            .new_leaf(Style {
                position: Position::Fixed,
                inset: taffy::Rect {
                    left: length(10.0),
                    right: auto(),
                    top: auto(),
                    bottom: length(20.0),
                },
                size: Size {
                    width: length(80.0),
                    height: length(30.0),
                },
                ..Style::default()
            })
            .expect("fixed_direct");
        let fixed_in_abs = tree
            .new_leaf(Style {
                position: Position::Fixed,
                inset: taffy::Rect {
                    left: auto(),
                    right: length(15.0),
                    top: auto(),
                    bottom: length(10.0),
                },
                size: Size {
                    width: length(50.0),
                    height: length(25.0),
                },
                ..Style::default()
            })
            .expect("fixed_in_abs");
        let abs_box = tree
            .new_with_children(
                Style {
                    display: Display::Block,
                    position: Position::Absolute,
                    inset: taffy::Rect {
                        left: length(0.0),
                        right: auto(),
                        top: length(0.0),
                        bottom: auto(),
                    },
                    size: Size {
                        width: length(100.0),
                        height: length(100.0),
                    },
                    ..Style::default()
                },
                &[fixed_in_abs],
            )
            .expect("abs_box");
        let tall = tree
            .new_leaf(Style {
                size: Size {
                    width: length(400.0),
                    height: length(2000.0),
                },
                ..Style::default()
            })
            .expect("tall");
        let root = tree
            .new_with_children(
                Style {
                    display: Display::Block,
                    size: Size {
                        width: length(400.0),
                        height: auto(),
                    },
                    min_size: Size {
                        width: auto(),
                        height: length(300.0),
                    },
                    ..Style::default()
                },
                &[tall, fixed_direct, abs_box],
            )
            .expect("root");

        let measure = |inputs, _, _: Option<&mut ()>, style: &Style, calcs: &CalcArena| {
            taffy::compute_leaf_layout(
                inputs,
                style,
                |val, basis| calcs.resolve(val, basis),
                |_, _| Size::ZERO,
            )
        };
        tree.compute_layout_with_viewport(
            root,
            Size {
                width: AvailableSpace::Definite(400.0),
                height: AvailableSpace::MaxContent,
            },
            Size {
                width: 400.0,
                height: 300.0,
            },
            TaffyDirection::Ltr,
            measure,
        )
        .expect("layout 1");

        // Document is 2000px tall, but both fixed elements pin to the 300px viewport bottom!
        assert_eq!(tree.layout(root).unwrap().size.height, 2000.0);
        assert_eq!(tree.layout(fixed_direct).unwrap().location.y, 250.0);
        assert_eq!(tree.layout(fixed_in_abs).unwrap().location.x, 335.0);
        assert_eq!(tree.layout(fixed_in_abs).unwrap().location.y, 265.0);

        // Changing viewport height to 500px without mutating root style refreshes fixed ICB.
        tree.compute_layout_with_viewport(
            root,
            Size {
                width: AvailableSpace::Definite(400.0),
                height: AvailableSpace::MaxContent,
            },
            Size {
                width: 400.0,
                height: 500.0,
            },
            TaffyDirection::Ltr,
            measure,
        )
        .expect("layout 2");
        assert_eq!(tree.layout(fixed_direct).unwrap().location.y, 450.0);
        assert_eq!(tree.layout(fixed_in_abs).unwrap().location.y, 465.0);
    }

    #[test]
    fn hoisted_children_bijection_prevents_round_layout_panic_on_display_none_and_remove() {
        use taffy::prelude::{Position, Rect, length};

        let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
        let abs = tree
            .new_leaf(Style {
                position: Position::Absolute,
                inset: Rect {
                    top: length(0.0),
                    left: length(0.0),
                    ..Rect::auto()
                },
                size: Size {
                    width: length(20.0),
                    height: length(20.0),
                },
                ..Style::default()
            })
            .expect("abs");
        let cb = tree
            .new_with_children(
                Style {
                    position: Position::Relative,
                    size: Size {
                        width: length(100.0),
                        height: length(100.0),
                    },
                    ..Style::default()
                },
                &[abs],
            )
            .expect("cb");
        let outer = tree
            .new_with_children(Style::default(), &[cb])
            .expect("outer");
        let root = tree
            .new_with_children(Style::default(), &[outer])
            .expect("root");
        let measure = |inputs, _, _: Option<&mut ()>, style: &Style, calcs: &CalcArena| {
            taffy::compute_leaf_layout(
                inputs,
                style,
                |val, basis| calcs.resolve(val, basis),
                |_, _| Size::ZERO,
            )
        };
        let avail = Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(200.0),
        };
        let icb = Size {
            width: 200.0,
            height: 200.0,
        };
        tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
            .expect("frame 1");
        assert_eq!(tree.hoisted_children(cb).unwrap(), &[abs]);

        // Frame 2: hide `outer` (`PerformHiddenLayout` reaches `cb`), then remove `abs` -> must not panic!
        tree.set_style(
            outer,
            Style {
                display: Display::None,
                ..Style::default()
            },
        )
        .expect("hide outer");
        tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
            .expect("frame 2 hidden");
        assert!(tree.hoisted_children(cb).unwrap().is_empty());

        tree.remove(abs).expect("remove abs");
        tree.compute_layout_with_viewport(root, avail, icb, TaffyDirection::Ltr, measure)
            .expect("frame 3 after remove");
    }

    #[test]
    fn reorder_in_flow_slots_pins_oof_and_avoids_spurious_order_dirty() {
        use taffy::prelude::Position;

        let mut tree: CalcTaffyTree<()> = CalcTaffyTree::new();
        let a = tree.new_leaf(Style::default()).expect("a");
        let abs1 = tree
            .new_leaf(Style {
                position: Position::Absolute,
                ..Style::default()
            })
            .expect("abs1");
        let b = tree.new_leaf(Style::default()).expect("b");
        let abs2 = tree
            .new_leaf(Style {
                position: Position::Absolute,
                ..Style::default()
            })
            .expect("abs2");
        let flex = tree
            .new_with_children(
                Style {
                    display: Display::Flex,
                    ..Style::default()
                },
                &[a, abs1, b, abs2],
            )
            .expect("flex");

        // Changing OOF order or monotonic in-flow order must NOT reorder or return true.
        assert!(!tree.set_order(abs1, 99).unwrap());
        assert!(!tree.set_order(b, 5).unwrap());
        assert_eq!(tree.layout_children(flex).unwrap(), &[a, abs1, b, abs2]);

        // Only when `a` gets a larger order than `b` do the in-flow slots swap while OOF slots stay pinned!
        assert!(tree.set_order(a, 10).unwrap());
        assert_eq!(tree.layout_children(flex).unwrap(), &[b, abs1, a, abs2]);

        // Non-flex/grid block container: `set_order` never dirties layout.
        let c1 = tree.new_leaf(Style::default()).expect("c1");
        let c2 = tree.new_leaf(Style::default()).expect("c2");
        let block = tree
            .new_with_children(
                Style {
                    display: Display::Block,
                    ..Style::default()
                },
                &[c1, c2],
            )
            .expect("block");
        assert!(!tree.set_order(c1, 2).unwrap());
        assert_eq!(tree.layout_children(block).unwrap(), &[c1, c2]);
    }
}
