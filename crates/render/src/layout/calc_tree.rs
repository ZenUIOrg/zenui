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
use taffy::tree::traits::CacheTree;
use taffy::tree::{
    Cache, ClearState, DetailedLayoutInfo, LayoutBlockContainer, LayoutContainingBlock,
    LayoutFlexboxContainer, LayoutGridContainer, LayoutPartialTree, RoundTree, TaffyError,
    TaffyResult, TraversePartialTree, TraverseTree,
};
use taffy::{
    DetailedGridInfo, LayoutInput, LayoutOutput, RunMode, compute_block_layout,
    compute_cached_layout, compute_flexbox_layout, compute_grid_layout, compute_hidden_layout,
    compute_oof_layout, compute_root_layout, round_layout,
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

struct NodeSlot<NodeContext> {
    generation: u32,
    live: bool,
    style: Style,
    children: Vec<NodeId>,
    hoisted_children: Vec<NodeId>,
    parent: Option<NodeId>,
    unrounded_layout: Layout,
    final_layout: Layout,
    detailed_layout_info: DetailedLayoutInfo,
    cache: Cache,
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
            slot.children.clear();
            slot.hoisted_children.clear();
            slot.parent = None;
            slot.unrounded_layout = Layout::new();
            slot.final_layout = Layout::new();
            slot.detailed_layout_info = DetailedLayoutInfo::None;
            slot.cache = Cache::new();
            slot.context = context;
            Self::encode_id(index, slot.generation)
        } else {
            let index = self.slots.len();
            let generation = 1;
            self.slots.push(NodeSlot {
                generation,
                live: true,
                style,
                children: Vec::new(),
                hoisted_children: Vec::new(),
                parent: None,
                unrounded_layout: Layout::new(),
                final_layout: Layout::new(),
                detailed_layout_info: DetailedLayoutInfo::None,
                cache: Cache::new(),
                context,
            });
            Self::encode_id(index, generation)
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
        self.slots[idx].style = style;
        self.mark_dirty_idx(idx);
        Ok(())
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
        for old_child in old {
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
            self.mark_dirty_idx(parent_idx);
        }
        let children = std::mem::take(&mut self.slots[idx].children);
        for child in children {
            if let Some(child_idx) = self.slot_index(child)
                && self.slots[child_idx].parent == Some(node)
            {
                self.slots[child_idx].parent = None;
            }
        }
        self.slots[idx].hoisted_children.clear();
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

    /// 以带真实 `calc()` 求值的视图运行完整布局与像素取整。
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
        let _ = self.slot(root)?;
        let mut view = CalcTaffyView {
            tree: self,
            measure_function,
        };
        compute_root_layout(&mut view, root, available_space);
        round_layout(&mut view, root);
        Ok(())
    }
}

struct CalcTaffyView<'a, NodeContext, MeasureFn> {
    tree: &'a mut CalcTaffyTree<NodeContext>,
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
            self.tree.slots[idx].final_layout = Layout::with_order(0);
            return compute_hidden_layout(self, node_id);
        }
        compute_cached_layout(self, node_id, inputs, |view, node_id, inputs| {
            let idx = view.slot_idx(node_id);
            let display_mode = view.tree.slots[idx].style.display;
            let has_children = !view.tree.slots[idx].children.is_empty();
            let mut output = match (display_mode, has_children) {
                (Display::None, _) => compute_hidden_layout(view, node_id),
                (Display::Block, true) => compute_block_layout(view, node_id, inputs, block_ctx),
                (Display::FlowRoot, true) => compute_block_layout(view, node_id, inputs, None),
                (Display::Flex, true) => compute_flexbox_layout(view, node_id, inputs),
                (Display::Grid, true) => compute_grid_layout(view, node_id, inputs),
                (_, false) => {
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
        self.tree.slots[idx].children.iter().copied()
    }

    fn child_count(&self, parent_node_id: NodeId) -> usize {
        let idx = self.slot_idx(parent_node_id);
        self.tree.slots[idx].children.len()
    }

    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId {
        let idx = self.slot_idx(parent_node_id);
        self.tree.slots[idx].children[child_index]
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
        self.tree.slots[idx].hoisted_children.clear();
    }

    fn add_hoisted_children(&mut self, node_id: NodeId, hoisted: &[NodeId]) {
        let idx = self.slot_idx(node_id);
        self.tree.slots[idx]
            .hoisted_children
            .extend_from_slice(hoisted);
    }

    fn get_detailed_layout_info(&self, node_id: NodeId) -> &DetailedLayoutInfo {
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
}
