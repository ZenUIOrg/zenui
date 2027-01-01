//! 同级 z 排序、窗口 overlay 层的提升与锚点 overlay 栈。
//!
//! 绘制顺序是逻辑树的递归先序：同一层内每个元素的子树保持连续，兄弟按
//! `(z-index, 声明顺序)` 升序发射。未声明 z-index 的元素参与同级 0 层；
//! 声明值只在同一父级的兄弟之间比较，因此子树的层叠是局部的。
//!
//! 窗口 overlay 层有两类根：`SceneEnv::with_overlay_roots` 标记的页面子树
//! （逻辑树位置、布局与辅助功能顺序不变，只把整棵子树推迟到页面内容之后
//! 发射）与 `overlay` intrinsic（子树脱离页面流，由锚点放置决定矩形）。
//! 两类根一起按 `(z-index, 快照逻辑顺序)` 排序；intrinsic overlay 的嵌套
//! 子 overlay 总是在父 overlay 之后发射，保持栈顺序。绘制、命中与 damage
//! 都读取这一份最终顺序；辅助功能树仍按快照逻辑顺序发布。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{NodeId, PresentationSnapshot, SnapshotNode};

use crate::SceneError;
use crate::layout::geometry::{Point, Rect};
use crate::layout::layout_error;
use crate::paint::Scrollbar;

use super::build::Kind;
use super::clip_path::ResolvedClipPath;
use super::element::SceneElement;
use super::interaction::SceneEnv;
use super::overlay::OverlaySpec;
use super::paint_record::{
    DisplayItem, DisplayItemKey, DisplayList, DisplayPayload, EffectSpan, ElementPart, PaintChunk,
    PaintElement,
};
use super::property_tree::{ClipId, EffectId, PropertyTrees, TransformId, union_non_empty};
use super::pseudo::PaintKey;
use super::retained::RetainedLayout;

/// 一个元素最终进入的窗口层。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SceneLayer {
    /// 页面内容层：正常流、绝对定位与 z-index 元素都在这一层。
    Content,
    /// 窗口 overlay 层；绘制在页面内容之后，命中在页面内容之前。
    Overlay,
}

/// 一个被提升到 overlay 层、等待页面内容发射完的页面根。
pub(super) struct PendingOverlay {
    pub(super) id: NodeId,
    pub(super) node: TaffyNodeId,
    pub(super) origin: Point,
    pub(super) content_origin: Point,
    /// overlay 层是独立的命中根；单元之间不再穿透到页面祖先。
    pub(super) parent: Option<NodeId>,
    /// 提升前所在的变换帧（保留祖先变换/滚动，仅推迟发射层）。
    pub(super) transform_id: TransformId,
    pub(super) local_offset: Point,
    /// 提升前在目标布局中的包含块父变换帧。
    pub(super) target_parent: super::layout_overlay::TargetParentFrame,
    /// 提升前实际生效的祖先裁剪（环境标记的 overlay 根保持页面裁剪）。
    pub(super) clip_id: ClipId,
    /// 提升前对 `position: fixed` 后代仍生效的 `clip-path` 链。
    pub(super) clip_for_fixed: ClipId,
    /// 提升前 DOM 祖先栈上激活的 `clip-path`（供内部定位后代准确补挂与包含块深度对齐的 DOM `clip-path`）。
    pub(super) active_clip_paths: Vec<(EffectId, TransformId, Point, Arc<ResolvedClipPath>)>,
    /// 提升前在视口坐标系下已解析的祖先滚动/布局裁剪矩形（供旧诊断字段填充）。
    pub(super) clip: Rect,
}

/// overlay 层里的一个发射单元；嵌套单元在父单元之后发射。
pub(super) struct LiftedRoot {
    pub(super) id: NodeId,
    pub(super) node: TaffyNodeId,
    /// `true` 是 `overlay` intrinsic；`false` 是环境标记的页面子树。
    pub(super) intrinsic: bool,
    pub(super) children: Vec<LiftedRoot>,
}

/// 本次构建的层叠输入：环境 overlay 根、逻辑序与待发射的 overlay 栈。
pub(super) struct Stacking {
    overlay_roots: HashSet<NodeId>,
    pending: Vec<PendingOverlay>,
    units: Vec<LiftedRoot>,
    /// 关闭的 `overlay` 子树里的全部元素身份。
    ///
    /// 这些元素仍在已提交快照里，但本帧不参与布局与绘制；锚点事实据此把
    /// “存在但被关闭子树隐藏”和“节点身份不存在”区分开。
    hidden: HashSet<NodeId>,
}

impl Stacking {
    /// 收集 overlay 根并建立发射顺序。
    ///
    /// 关闭的 `overlay` 子树整体跳过，包括其中的嵌套 overlay 与环境标记
    /// 根；`overlay` 子树的嵌套根总是排在父根之后。
    pub(super) fn new(
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        layout: &RetainedLayout,
    ) -> Result<Self, SceneError> {
        let overlay_roots: HashSet<NodeId> = env.overlay_roots().iter().copied().collect();
        // 没有 lifted 根时不做任何索引或遍历：普通页面保持 B02 之前的构建成本。
        let has_intrinsic = snapshot
            .elements()
            .any(|element| element.tag() == "overlay");
        if overlay_roots.is_empty() && !has_intrinsic {
            let mut hidden = HashSet::new();
            if layout.cascade.is_active() {
                for root in snapshot.roots() {
                    if let SnapshotNode::Element(element) = root {
                        collect_display_none_hidden(element, layout, &mut hidden);
                    }
                }
            }
            return Ok(Self {
                overlay_roots,
                pending: Vec::new(),
                units: Vec::new(),
                hidden,
            });
        }
        let logical_order = build_paint_order(snapshot, layout);
        let mut units = Vec::new();
        let mut hidden = HashSet::new();
        for root in snapshot.roots() {
            if let SnapshotNode::Element(element) = root {
                collect(
                    element,
                    true,
                    false,
                    &overlay_roots,
                    layout,
                    &logical_order,
                    &mut units,
                    &mut hidden,
                )?;
            }
        }
        sort_units(&mut units, layout, &logical_order);
        Ok(Self {
            overlay_roots,
            pending: Vec::new(),
            units,
            hidden,
        })
    }

    /// 关闭的 overlay 子树里的元素身份；事实取样用它区分隐藏与不存在。
    pub(super) fn take_hidden(&mut self) -> HashSet<NodeId> {
        std::mem::take(&mut self.hidden)
    }

    /// 元素是否是环境标记的 overlay 根；发射页面内容时据此推迟子树。
    pub(super) fn is_overlay_root(&self, id: NodeId) -> bool {
        self.overlay_roots.contains(&id)
    }

    /// 记下一个推迟到 overlay 层发射的页面根。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn defer(
        &mut self,
        node: TaffyNodeId,
        origin: Point,
        content_origin: Point,
        id: NodeId,
        transform_id: TransformId,
        local_offset: Point,
        target_parent: super::layout_overlay::TargetParentFrame,
        clip_id: ClipId,
        clip_for_fixed: ClipId,
        active_clip_paths: Vec<(EffectId, TransformId, Point, Arc<ResolvedClipPath>)>,
        clip: Rect,
    ) {
        self.pending.push(PendingOverlay {
            id,
            node,
            origin,
            content_origin,
            parent: None,
            transform_id,
            local_offset,
            target_parent,
            clip_id,
            clip_for_fixed,
            active_clip_paths,
            clip,
        });
    }

    /// 取出本次构建的 overlay 栈。
    pub(super) fn take_units(&mut self) -> Vec<LiftedRoot> {
        std::mem::take(&mut self.units)
    }

    /// 本次构建实际打开的全部 intrinsic overlay 根及其布局节点。
    ///
    /// 只包含 `overlay` intrinsic；环境标记的页面根是页面子树，不参与进出场
    /// 动画。嵌套 overlay 按父单元之后收集，与发射顺序一致。
    pub(super) fn intrinsic_roots(&self) -> Vec<(NodeId, TaffyNodeId)> {
        fn collect(unit: &LiftedRoot, out: &mut Vec<(NodeId, TaffyNodeId)>) {
            if unit.intrinsic {
                out.push((unit.id, unit.node));
            }
            for child in &unit.children {
                collect(child, out);
            }
        }
        let mut roots = Vec::new();
        for unit in &self.units {
            collect(unit, &mut roots);
        }
        roots
    }

    /// 取出页面内容里被推迟的环境 overlay 根，供发射阶段查回原点。
    pub(super) fn take_pending(&mut self) -> Vec<PendingOverlay> {
        std::mem::take(&mut self.pending)
    }
}

/// 递归收集一个快照节点的 lifted 子树。
///
/// `inside_unit` 表示当前节点已在某个 lifted 单元内部：环境标记根在单元内部
/// 不再单独提升（B02 语义），而 intrinsic overlay 总是作为独立单元发射。
#[allow(clippy::too_many_arguments)]
fn collect(
    element: &zenui_presentation::SnapshotElement,
    ancestors_open: bool,
    inside_unit: bool,
    overlay_roots: &HashSet<NodeId>,
    layout: &RetainedLayout,
    logical_order: &HashMap<NodeId, u64>,
    out: &mut Vec<LiftedRoot>,
    hidden: &mut HashSet<NodeId>,
) -> Result<(), SceneError> {
    if layout
        .element_node(element.id())
        .is_some_and(|node| layout.is_node_display_none(node))
    {
        collect_hidden(element, hidden);
        return Ok(());
    }
    if element.tag() == "overlay" {
        let open = ancestors_open && OverlaySpec::open_of(element)?;
        if !open {
            collect_hidden(element, hidden);
            return Ok(());
        }
        let node = layout
            .element_node(element.id())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay element has no retained layout node"),
            })?;
        let mut children = Vec::new();
        for child in element.children() {
            if let SnapshotNode::Element(child) = child {
                collect(
                    child,
                    true,
                    true,
                    overlay_roots,
                    layout,
                    logical_order,
                    &mut children,
                    hidden,
                )?;
            }
        }
        sort_units(&mut children, layout, logical_order);
        out.push(LiftedRoot {
            id: element.id(),
            node,
            intrinsic: true,
            children,
        });
        return Ok(());
    }
    if overlay_roots.contains(&element.id()) && !inside_unit {
        let node = layout
            .element_node(element.id())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay root has no retained layout node"),
            })?;
        let mut children = Vec::new();
        for child in element.children() {
            if let SnapshotNode::Element(child) = child {
                collect(
                    child,
                    ancestors_open,
                    true,
                    overlay_roots,
                    layout,
                    logical_order,
                    &mut children,
                    hidden,
                )?;
            }
        }
        sort_units(&mut children, layout, logical_order);
        out.push(LiftedRoot {
            id: element.id(),
            node,
            intrinsic: false,
            children,
        });
        return Ok(());
    }
    for child in element.children() {
        if let SnapshotNode::Element(child) = child {
            collect(
                child,
                ancestors_open,
                inside_unit,
                overlay_roots,
                layout,
                logical_order,
                out,
                hidden,
            )?;
        }
    }
    Ok(())
}

/// 收集一个关闭 overlay 子树里的全部元素身份（含根）。
fn collect_display_none_hidden(
    element: &zenui_presentation::SnapshotElement,
    layout: &RetainedLayout,
    hidden: &mut HashSet<NodeId>,
) {
    if layout
        .element_node(element.id())
        .is_some_and(|node| layout.is_node_display_none(node))
    {
        collect_hidden(element, hidden);
        return;
    }
    for child in element.children() {
        if let SnapshotNode::Element(child) = child {
            collect_display_none_hidden(child, layout, hidden);
        }
    }
}

fn collect_hidden(element: &zenui_presentation::SnapshotElement, hidden: &mut HashSet<NodeId>) {
    hidden.insert(element.id());
    for child in element.children() {
        if let SnapshotNode::Element(child) = child {
            collect_hidden(child, hidden);
        }
    }
}

/// 按绘制树有效子序为每个元素分配单调序号：Flex/Grid 容器内的流内子项按 `(order, DOM 序)` 稳定重排，
/// 脱离正常流的子项与普通容器保持声明顺序；用于同级提升 overlay 单元的稳定排序。
fn build_paint_order(
    snapshot: &PresentationSnapshot,
    layout: &RetainedLayout,
) -> HashMap<NodeId, u64> {
    fn walk(
        element: &zenui_presentation::SnapshotElement,
        layout: &RetainedLayout,
        next: &mut u64,
        out: &mut HashMap<NodeId, u64>,
    ) {
        out.insert(element.id(), *next);
        *next += 1;
        let reorderable = layout
            .element_node(element.id())
            .and_then(|node| layout.meta.get(&node))
            .and_then(|meta| meta.style.as_ref())
            .is_some_and(|s| {
                #[cfg(feature = "css-grid")]
                {
                    matches!(
                        s.display,
                        taffy::prelude::Display::Flex | taffy::prelude::Display::Grid
                    )
                }
                #[cfg(not(feature = "css-grid"))]
                {
                    matches!(s.display, taffy::prelude::Display::Flex)
                }
            });
        if !reorderable {
            for child in element.children() {
                if let SnapshotNode::Element(child_el) = child {
                    walk(child_el, layout, next, out);
                }
            }
            return;
        }
        let children: Vec<&SnapshotNode> = element.children().collect();
        let ordered = crate::layout::calc_tree::reorder_in_flow_slots(&children, |child| {
            let SnapshotNode::Element(child_el) = child else {
                return Some(0);
            };
            if child_el.tag() == "overlay" {
                return None;
            }
            let node = layout.element_node(child_el.id())?;
            let meta = layout.meta.get(&node)?;
            if meta.style.as_ref().is_some_and(|s| {
                s.position.is_out_of_flow() || s.display == taffy::prelude::Display::None
            }) {
                None
            } else {
                Some(meta.order)
            }
        });
        for child in ordered.as_deref().unwrap_or(&children) {
            if let SnapshotNode::Element(child_el) = child {
                walk(child_el, layout, next, out);
            }
        }
    }

    let mut out = HashMap::new();
    let mut next = 0_u64;
    for root in snapshot.roots() {
        if let SnapshotNode::Element(element) = root {
            walk(element, layout, &mut next, &mut out);
        }
    }
    out
}

fn sort_units(
    units: &mut [LiftedRoot],
    layout: &RetainedLayout,
    logical_order: &HashMap<NodeId, u64>,
) {
    units.sort_by_key(|unit| {
        (
            z_index_of(layout, unit.node),
            logical_order.get(&unit.id).copied().unwrap_or(u64::MAX),
        )
    });
}

/// 一个元素的显式 z-index；未声明按 0 参与同级排序。
pub(super) fn z_index_of(layout: &RetainedLayout, node: TaffyNodeId) -> i32 {
    layout
        .meta
        .get(&node)
        .and_then(|meta| meta.resolved)
        .and_then(|resolved| resolved.z_index())
        .unwrap_or(0)
}

/// 一个按顺序排列的直接元素/伪元素子节点（Phase 1 DOM 遍历顺序；`order` 已由 `layout_children` 排好）。
pub(super) fn dom_children(
    layout: &RetainedLayout,
    node: TaffyNodeId,
) -> Result<Vec<TaffyNodeId>, SceneError> {
    let children = layout.tree.layout_children(node).map_err(layout_error)?;
    if children.is_empty() {
        return Ok(Vec::new());
    }
    Ok(children
        .iter()
        .copied()
        .filter(|child| {
            let Some(meta) = layout.meta.get(child) else {
                return false;
            };
            matches!(meta.kind, Kind::Element(_) | Kind::Pseudo(_, _))
                && !meta
                    .style
                    .as_ref()
                    .is_some_and(|s| s.display == taffy::prelude::Display::None)
        })
        .collect())
}

/// Phase 1 收集的内联覆盖式滚动条（随所属滚动容器的变换、裁剪与效果组一并发射）。
pub(super) struct CollectedScrollbar {
    pub(super) scrollbar: Scrollbar,
    pub(super) transform_id: TransformId,
    pub(super) local_offset: Point,
    pub(super) clip_id: ClipId,
    pub(super) effect_id: EffectId,
    pub(super) world_paint_bounds: Rect,
}

/// Phase 1 (DOM 遍历) 收集的单个节点记录（真实元素或 `::before`/`::after` 合成盒）。
pub(super) struct CollectedNode {
    pub(super) paint_key: PaintKey,
    pub(super) owner_id: NodeId,
    /// `Scene::elements` 中的原始下标（伪元素为 `None`）。
    pub(super) scene_element_idx: Option<usize>,
    /// 元素边框盒是否与当前视口和有效裁剪相交（驱动 `Scene::visible`）。
    pub(super) hit_visible: bool,
    /// 元素本地坐标绘制载荷（`visibility: hidden` 或离屏剔除时为 `None`）。
    pub(super) paint_element: Option<Arc<PaintElement>>,
    /// 是否包含需要 `vello_gpu` 滤镜层的绘制原语（模糊外/内阴影、模糊文本阴影）。
    pub(super) has_filter_op: bool,
    pub(super) transform_id: TransformId,
    pub(super) local_offset: Point,
    pub(super) self_clip_id: ClipId,
    pub(super) effect_id: EffectId,
    /// 本节点是否新建了 `EffectNode`（保证与 CSS 层叠上下文一一对应且区间连续）。
    pub(super) owns_effect: bool,
    /// 是否建立 CSS 层叠上下文（8 大触发器任一成立）。
    pub(super) creates_stacking_context: bool,
    /// 是否为定位元素（`relative | absolute | fixed | sticky`）。
    pub(super) is_positioned: bool,
    /// 是否为块级容器内的浮动元素（`float != none`）。
    pub(super) is_floated: bool,
    pub(super) z_index: Option<i32>,
    pub(super) tree_order: u32,
    pub(super) scrollbars: Vec<CollectedScrollbar>,
    pub(super) children: Vec<u32>,
    pub(super) world_paint_bounds: Rect,
}

/// Phase 1 收集完毕的整帧 DOM 结构，供 Phase 2 按 CSS 2.2 Appendix E 组装 [`DisplayList`]。
#[derive(Default)]
pub(super) struct CollectedTree {
    pub(super) nodes: Vec<CollectedNode>,
    pub(super) content_roots: Vec<u32>,
    pub(super) root_scrollbars: Vec<CollectedScrollbar>,
    pub(super) overlay_roots: Vec<u32>,
    next_order: u32,
}

impl CollectedTree {
    pub(super) fn alloc_order(&mut self) -> u32 {
        let ord = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        ord
    }

    pub(super) fn push_node(&mut self, node: CollectedNode) -> u32 {
        let idx = self.nodes.len() as u32;
        self.nodes.push(node);
        idx
    }
}

struct DisplayListBuilder<'a> {
    pt: &'a mut PropertyTrees,
    items: super::paint_record::PagedItems,
    chunks: Vec<PaintChunk>,
    effect_spans: Vec<EffectSpan>,
    active_span_stack: Vec<u32>,
    force_new_chunk: bool,
    element_order: Vec<(usize, bool)>,
    recorded_elements: HashSet<usize>,
}

impl<'a> DisplayListBuilder<'a> {
    fn new(pt: &'a mut PropertyTrees, elem_cap: usize) -> Self {
        let mut builder = Self {
            pt,
            items: super::paint_record::PagedItems::new(),
            chunks: Vec::new(),
            effect_spans: Vec::new(),
            active_span_stack: Vec::new(),
            force_new_chunk: true,
            element_order: Vec::with_capacity(elem_cap),
            recorded_elements: HashSet::with_capacity(elem_cap),
        };
        builder.begin_effect_span(EffectId::ROOT);
        builder
    }

    fn begin_effect_span(&mut self, effect_id: EffectId) -> u32 {
        let span_idx = self.effect_spans.len() as u32;
        let parent_span = self.active_span_stack.last().copied();
        self.effect_spans.push(EffectSpan {
            effect_id,
            parent_span,
            item_start: self.items.len() as u32,
            item_end: self.items.len() as u32,
            chunk_start: self.chunks.len() as u32,
            chunk_end: self.chunks.len() as u32,
            world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
        });
        self.active_span_stack.push(span_idx);
        self.force_new_chunk = true;
        span_idx
    }

    fn end_effect_span(&mut self, span_idx: u32) {
        let popped = self.active_span_stack.pop();
        debug_assert_eq!(popped, Some(span_idx));
        let span = &mut self.effect_spans[span_idx as usize];
        span.item_end = self.items.len() as u32;
        span.chunk_end = self.chunks.len() as u32;
        self.force_new_chunk = true;
    }

    fn record_scene_element(&mut self, node: &CollectedNode) {
        if let Some(idx) = node.scene_element_idx
            && self.recorded_elements.insert(idx)
        {
            self.element_order.push((idx, node.hit_visible));
        }
    }

    fn push_item(&mut self, item: DisplayItem) {
        if item.has_filter_op {
            self.pt.effects.mark_has_filter(item.effect_id);
        }
        self.pt
            .effects
            .include_bounds(item.effect_id, item.world_paint_bounds);
        let item_idx = self.items.len() as u32;
        let eff = item.effect_id;
        let wb = item.world_paint_bounds;
        self.items.push(item);

        // 保持每个 `PaintChunk` 严格同构（共享同一个 `EffectId` 且不跨 `EffectSpan` 边界）。
        let cur_span_chunk_start = self
            .active_span_stack
            .last()
            .map_or(0, |&s| self.effect_spans[s as usize].chunk_start);
        let can_extend = !self.force_new_chunk
            && (self.chunks.len() as u32) > cur_span_chunk_start
            && self
                .chunks
                .last()
                .is_some_and(|c| c.effect_id == eff && c.item_end == item_idx);
        self.force_new_chunk = false;
        if can_extend {
            let chunk = self.chunks.last_mut().expect("chunk exists");
            chunk.item_end = item_idx + 1;
            chunk.world_bounds = union_non_empty(chunk.world_bounds, wb);
        } else {
            self.chunks.push(PaintChunk {
                effect_id: eff,
                item_start: item_idx,
                item_end: item_idx + 1,
                world_bounds: wb,
            });
        }
    }

    fn push_element(&mut self, node: &CollectedNode, part: ElementPart) {
        if part != ElementPart::ForegroundOnly {
            self.record_scene_element(node);
        }
        let Some(el) = &node.paint_element else {
            return;
        };
        let has_filter_op = match part {
            ElementPart::Full => node.has_filter_op,
            ElementPart::BackdropOnly => has_backdrop_filter_op(el),
            ElementPart::ForegroundOnly => has_foreground_filter_op(el),
        };
        self.push_item(DisplayItem {
            key: DisplayItemKey::Element(node.paint_key, part),
            owner_id: Some(node.owner_id),
            scene_element_idx: node.scene_element_idx.map(|idx| idx as u32),
            transform_id: node.transform_id,
            clip_id: node.self_clip_id,
            effect_id: node.effect_id,
            local_offset: node.local_offset,
            world_paint_bounds: node.world_paint_bounds,
            has_filter_op,
            payload: DisplayPayload::Element {
                element: Arc::clone(el),
                part,
            },
        });
    }

    fn push_scrollbars(&mut self, scrollbars: &[CollectedScrollbar]) {
        for bar in scrollbars {
            self.push_item(DisplayItem {
                key: DisplayItemKey::Scrollbar(bar.scrollbar.container(), bar.scrollbar.axis()),
                owner_id: bar.scrollbar.container(),
                scene_element_idx: None,
                transform_id: bar.transform_id,
                clip_id: bar.clip_id,
                effect_id: bar.effect_id,
                local_offset: bar.local_offset,
                world_paint_bounds: bar.world_paint_bounds,
                has_filter_op: false,
                payload: DisplayPayload::Scrollbar(Box::new(bar.scrollbar)),
            });
        }
    }

    fn finish(mut self) -> (DisplayList, Vec<(usize, bool)>) {
        self.end_effect_span(0);
        self.pt.effects.finalize(&self.pt.transforms);
        for span in &mut self.effect_spans {
            span.world_bounds = self.pt.effects.get(span.effect_id).subtree_world_bounds;
        }
        (
            DisplayList {
                items: self.items,
                chunks: Arc::new(self.chunks),
                effect_spans: Arc::new(self.effect_spans),
                image_item_indices: super::paint_record::empty_u32_arc(),
                filtered_span_indices: super::paint_record::empty_u32_arc(),
                backdrop_span_indices: super::paint_record::empty_u32_arc(),
                effect_to_span: super::paint_record::empty_u32_arc(),
                spatial_grid: super::paint_record::empty_spatial_grid_arc(),
                well_formed: true,
            },
            self.element_order,
        )
    }
}

pub(super) fn has_backdrop_filter_op(el: &PaintElement) -> bool {
    if el.resolved.shadow().is_some_and(|s| s.blur() > 0.0) {
        return true;
    }
    el.paint_visuals
        .as_deref()
        .and_then(|v| v.box_shadows.as_deref())
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0))
}

pub(super) fn has_foreground_filter_op(el: &PaintElement) -> bool {
    let Some(v) = el.paint_visuals.as_deref() else {
        return false;
    };
    let own_ts = v
        .text_shadows
        .as_deref()
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0));
    let sel_ts = v
        .selection_visual
        .as_ref()
        .and_then(|s| s.text_shadows.as_deref())
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0));
    let ph_ts = v
        .placeholder_visual
        .as_ref()
        .and_then(|p| p.text_shadows.as_deref())
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0));
    own_ts || sel_ts || ph_ts
}

pub(super) fn element_has_filter_op(el: &PaintElement) -> bool {
    has_backdrop_filter_op(el) || has_foreground_filter_op(el)
}

fn has_foreground_content(el: &PaintElement) -> bool {
    el.checkbox_native_indicator
        || el.icon.is_some()
        || el.image.is_some()
        || !el.text.is_empty()
        || !el.decorations.is_empty()
        || !el.propagated_decorations.is_empty()
        || el.caret.is_some()
        || el.resolved.outline_width() > 0.0
}

fn collect_buckets_from_slice(
    tree: &CollectedTree,
    children: &[u32],
    subtree_ends: &[u32],
    neg_scs: &mut Vec<(i32, u32, u32)>,
    zero_and_pos_auto: &mut Vec<(u32, u32)>,
    pos_scs: &mut Vec<(i32, u32, u32)>,
    non_sc_scrollbars: &mut Vec<(u32, u32, u32)>,
) {
    for &child_idx in children {
        let child = &tree.nodes[child_idx as usize];
        if child.creates_stacking_context {
            match child.z_index {
                Some(z) if z < 0 => neg_scs.push((z, child.tree_order, child_idx)),
                Some(z) if z > 0 => pos_scs.push((z, child.tree_order, child_idx)),
                _ => zero_and_pos_auto.push((child.tree_order, child_idx)),
            }
        } else {
            if !child.scrollbars.is_empty() {
                non_sc_scrollbars.push((
                    child.tree_order,
                    subtree_ends[child_idx as usize],
                    child_idx,
                ));
            }
            if child.is_positioned {
                zero_and_pos_auto.push((child.tree_order, child_idx));
            }
            collect_buckets_from_slice(
                tree,
                &child.children,
                subtree_ends,
                neg_scs,
                zero_and_pos_auto,
                pos_scs,
                non_sc_scrollbars,
            );
        }
    }
}

fn compute_subtree_ends(tree: &CollectedTree) -> Vec<u32> {
    fn dfs(tree: &CollectedTree, idx: u32, ends: &mut [u32]) -> u32 {
        let mut max_order = tree.nodes[idx as usize].tree_order;
        for &child in &tree.nodes[idx as usize].children {
            max_order = max_order.max(dfs(tree, child, ends));
        }
        ends[idx as usize] = max_order;
        max_order
    }
    let mut ends = vec![0; tree.nodes.len()];
    for &root in &tree.content_roots {
        dfs(tree, root, &mut ends);
    }
    for &root in &tree.overlay_roots {
        dfs(tree, root, &mut ends);
    }
    ends
}

fn flush_expired_scrollbars(
    pending: &mut Vec<(u32, u32)>,
    next_order: u32,
    tree: &CollectedTree,
    out: &mut DisplayListBuilder<'_>,
) {
    // `pending` 按由外到内维护嵌套祖先栈；从栈顶逐个弹出自然产生“内层先绘、外层在上”的顺序。
    while pending.last().is_some_and(|&(end, _)| end < next_order) {
        if let Some((_, idx)) = pending.pop() {
            out.push_scrollbars(&tree.nodes[idx as usize].scrollbars);
        }
    }
}

fn emit_bucket5_with_scrollbars(
    tree: &CollectedTree,
    subtree_ends: &[u32],
    zero_and_pos_auto: &[(u32, u32)],
    non_sc_scrollbars: &[(u32, u32, u32)],
    out: &mut DisplayListBuilder<'_>,
) {
    let mut bar_idx = 0usize;
    let mut pending: Vec<(u32, u32)> = Vec::new();
    for &(order, idx) in zero_and_pos_auto {
        while let Some(&(bar_order, bar_end, bar_node)) = non_sc_scrollbars.get(bar_idx) {
            if bar_order > order {
                break;
            }
            flush_expired_scrollbars(&mut pending, bar_order, tree, out);
            pending.push((bar_end, bar_node));
            bar_idx += 1;
        }
        flush_expired_scrollbars(&mut pending, order, tree, out);
        let child = &tree.nodes[idx as usize];
        if child.creates_stacking_context {
            emit_stacking_context(tree, subtree_ends, idx, out);
        } else {
            out.push_element(child, ElementPart::Full);
            emit_in_flow_slice(tree, &child.children, false, out);
            emit_in_flow_slice(tree, &child.children, true, out);
        }
    }
    while let Some(&(bar_order, bar_end, bar_node)) = non_sc_scrollbars.get(bar_idx) {
        flush_expired_scrollbars(&mut pending, bar_order, tree, out);
        pending.push((bar_end, bar_node));
        bar_idx += 1;
    }
    for (_, idx) in pending.into_iter().rev() {
        out.push_scrollbars(&tree.nodes[idx as usize].scrollbars);
    }
}

fn emit_in_flow_slice(
    tree: &CollectedTree,
    children: &[u32],
    floats_only: bool,
    out: &mut DisplayListBuilder<'_>,
) {
    for &child_idx in children {
        let child = &tree.nodes[child_idx as usize];
        if child.creates_stacking_context || child.is_positioned {
            continue;
        }
        if !floats_only {
            if child.is_floated {
                continue;
            }
            out.push_element(child, ElementPart::Full);
            emit_in_flow_slice(tree, &child.children, false, out);
            if !child.scrollbars.is_empty() {
                // 非 SC 滚动容器同时建立 BFC，浮动后代收拢于容器滚动条之下。
                emit_in_flow_slice(tree, &child.children, true, out);
            }
        } else if child.is_floated {
            out.push_element(child, ElementPart::Full);
            emit_in_flow_slice(tree, &child.children, false, out);
            emit_in_flow_slice(tree, &child.children, true, out);
        } else if child.scrollbars.is_empty() {
            emit_in_flow_slice(tree, &child.children, true, out);
        }
    }
}

fn sort_stacking_buckets(
    neg_scs: &mut [(i32, u32, u32)],
    zero_and_pos_auto: &mut [(u32, u32)],
    pos_scs: &mut [(i32, u32, u32)],
    non_sc_scrollbars: &mut [(u32, u32, u32)],
) {
    crate::sort_util::sort_by_u64_key(neg_scs, |&(z, order, _)| {
        crate::sort_util::i32_u32_order_key(z, order)
    });
    crate::sort_util::sort_by_u64_key(zero_and_pos_auto, |&(order, _)| u64::from(order));
    crate::sort_util::sort_by_u64_key(pos_scs, |&(z, order, _)| {
        crate::sort_util::i32_u32_order_key(z, order)
    });
    crate::sort_util::sort_by_u64_key(non_sc_scrollbars, |&(order, _, _)| u64::from(order));
}

fn emit_stacking_context(
    tree: &CollectedTree,
    subtree_ends: &[u32],
    sc_idx: u32,
    out: &mut DisplayListBuilder<'_>,
) {
    let node = &tree.nodes[sc_idx as usize];
    let span_idx = node
        .owns_effect
        .then(|| out.begin_effect_span(node.effect_id));

    let mut neg_scs = Vec::new();
    let mut zero_and_pos_auto = Vec::new();
    let mut pos_scs = Vec::new();
    let mut non_sc_scrollbars = Vec::new();
    collect_buckets_from_slice(
        tree,
        &node.children,
        subtree_ends,
        &mut neg_scs,
        &mut zero_and_pos_auto,
        &mut pos_scs,
        &mut non_sc_scrollbars,
    );
    sort_stacking_buckets(
        &mut neg_scs,
        &mut zero_and_pos_auto,
        &mut pos_scs,
        &mut non_sc_scrollbars,
    );

    let has_in_flow = node.children.iter().any(|&c| {
        let ch = &tree.nodes[c as usize];
        !ch.creates_stacking_context && !ch.is_positioned
    });
    let split_root = node
        .paint_element
        .as_deref()
        .is_some_and(has_foreground_content)
        && (!neg_scs.is_empty() || has_in_flow);

    // 桶 1：层叠上下文根背景/外阴影/内阴影/边框（无前景或无交叠后代桶时一次性完整发射）。
    if split_root {
        out.push_element(node, ElementPart::BackdropOnly);
    } else {
        out.push_element(node, ElementPart::Full);
    }

    // 桶 2：负 `z-index` 子层叠上下文（按 `(z_index, 文档序)` 升序）。
    for &(_, _, child_sc) in &neg_scs {
        emit_stacking_context(tree, subtree_ends, child_sc, out);
    }

    // 桶 3：流内非定位块级后代，随后为同层浮动后代（CSS 2.2 Appendix E 第 4–5 步）。
    emit_in_flow_slice(tree, &node.children, false, out);
    emit_in_flow_slice(tree, &node.children, true, out);

    // 桶 4：若根被拆分，在此补发层叠上下文根前景（文本、装饰、caret、图标、图像、外轮廓）。
    if split_root {
        out.push_element(node, ElementPart::ForegroundOnly);
    }

    // 桶 5：非 SC 的定位 `z-index: auto` 后代与 `z-index: auto | 0` 子层叠上下文（按文档序），
    // 非 SC 滚动容器的内联滚动条紧随其自身后代之后、后续同级之前发射。
    emit_bucket5_with_scrollbars(
        tree,
        subtree_ends,
        &zero_and_pos_auto,
        &non_sc_scrollbars,
        out,
    );

    // 桶 6：正 `z-index` 子层叠上下文（按 `(z_index, 文档序)` 升序）。
    for &(_, _, child_sc) in &pos_scs {
        emit_stacking_context(tree, subtree_ends, child_sc, out);
    }

    // 桶 7：本层叠上下文容器自身的覆盖式滚动条。
    out.push_scrollbars(&node.scrollbars);

    if let Some(si) = span_idx {
        out.end_effect_span(si);
    }
}

/// 按 CSS 2.2 Appendix E 组装整帧 [`DisplayList`]，并将 `elements` 与 `visible` 重排为一致的绘制顺序。
///
/// 返回 `(display_list, old_to_new)`，后者将发射前序下标映射为最终 `elements` 下标，供 S07 增量基线索引复用。
pub(super) fn assemble_display_list(
    tree: &CollectedTree,
    pt: &mut PropertyTrees,
    elements: &mut Vec<SceneElement>,
    visible: &mut Vec<u32>,
) -> (DisplayList, Vec<Option<u32>>) {
    let mut out = DisplayListBuilder::new(pt, elements.len());
    let subtree_ends = compute_subtree_ends(tree);

    // 1. 页面内容层（合成视口根层叠上下文，含 `content_roots` 与窗口根滚动条）。
    let mut neg_scs = Vec::new();
    let mut zero_and_pos_auto = Vec::new();
    let mut pos_scs = Vec::new();
    let mut non_sc_scrollbars = Vec::new();
    collect_buckets_from_slice(
        tree,
        &tree.content_roots,
        &subtree_ends,
        &mut neg_scs,
        &mut zero_and_pos_auto,
        &mut pos_scs,
        &mut non_sc_scrollbars,
    );
    sort_stacking_buckets(
        &mut neg_scs,
        &mut zero_and_pos_auto,
        &mut pos_scs,
        &mut non_sc_scrollbars,
    );

    for &(_, _, child_sc) in &neg_scs {
        emit_stacking_context(tree, &subtree_ends, child_sc, &mut out);
    }
    emit_in_flow_slice(tree, &tree.content_roots, false, &mut out);
    emit_in_flow_slice(tree, &tree.content_roots, true, &mut out);
    emit_bucket5_with_scrollbars(
        tree,
        &subtree_ends,
        &zero_and_pos_auto,
        &non_sc_scrollbars,
        &mut out,
    );
    for &(_, _, child_sc) in &pos_scs {
        emit_stacking_context(tree, &subtree_ends, child_sc, &mut out);
    }
    out.push_scrollbars(&tree.root_scrollbars);

    // 2. 窗口 overlay 顶层：每个提升单元都是独立的顶层层叠上下文。
    for &root_idx in &tree.overlay_roots {
        emit_stacking_context(tree, &subtree_ends, root_idx, &mut out);
    }

    let (mut display_list, element_order) = out.finish();

    // 将 `scene.elements` 与 `scene.visible` 重排为最终 CSS 2.2 Appendix E 绘制顺序（零重复、零丢失），
    // 并同步重映射展示列表项的 O(1) 元素下标。
    let mut old_to_new: Vec<Option<u32>> = vec![None; elements.len()];
    let mut slots: Vec<Option<SceneElement>> = elements.drain(..).map(Some).collect();
    visible.clear();
    for (old_idx, hit_vis) in element_order {
        if let Some(el) = slots.get_mut(old_idx).and_then(Option::take) {
            let new_idx = elements.len() as u32;
            old_to_new[old_idx] = Some(new_idx);
            elements.push(el);
            if hit_vis {
                visible.push(new_idx);
            }
        }
    }
    // 兜底保留任何未挂入收集树的异常元素，避免静默丢失。
    for (old_idx, leftover) in slots.into_iter().enumerate() {
        if let Some(el) = leftover {
            let new_idx = elements.len() as u32;
            old_to_new[old_idx] = Some(new_idx);
            elements.push(el);
        }
    }
    for item in display_list.items.iter_mut() {
        if let Some(old_idx) = item.scene_element_idx {
            item.scene_element_idx = old_to_new.get(old_idx as usize).copied().flatten();
        }
    }

    (display_list, old_to_new)
}
