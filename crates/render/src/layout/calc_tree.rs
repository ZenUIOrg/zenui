//! 支持真实 CSS `calc()` / `min()` / `max()` / `clamp()` 求值的安全 Taffy 布局树。
//!
//! `taffy::TaffyTree::compute_layout_with_measure` 内置的视图把 `resolve_calc_value`
//! 硬编码为返回 `0.0`。本模块基于 `taffy` 公开的底层布局算法与 trait 家族提供同形状的
//! 安全容器 [`CalcTaffyTree`]，用零 `unsafe` 的无出处对齐标签指针（`without_provenance`）
//! 索引树内去重的 [`CalcArena`]，从而在 flexbox / grid / block / leaf 全部路径上真实求值
//! 百分比混合数学表达式，同时保持增量 `Cache` 行为与代际 `NodeId` 安全检查。

use std::collections::HashMap;
use std::fmt;
use std::ptr;

use taffy::compute::BlockContext;
use taffy::geometry::Size;
use taffy::prelude::{
    AvailableSpace, Dimension, Display, Layout, LengthPercentage, LengthPercentageAuto, NodeId,
    Style,
};
#[cfg(feature = "css-grid")]
use taffy::prelude::{
    GridTemplateComponent, MaxTrackSizingFunction, MinTrackSizingFunction, TrackSizingFunction,
};
use taffy::style::{ContainingBlockClaims, CoreStyle, Direction as TaffyDirection};
use taffy::tree::traits::CacheTree;
use taffy::tree::{
    Cache, ClearState, LayoutBlockContainer, LayoutContainingBlock, LayoutFlexboxContainer,
    LayoutPartialTree, OofPositioningArea, RoundTree, TraversePartialTree, TraverseTree,
};
#[cfg(feature = "css-grid")]
use taffy::tree::{DetailedLayoutInfo, LayoutGridContainer};
#[cfg(feature = "css-grid")]
use taffy::{DetailedGridInfo, compute_grid_layout};
use taffy::{
    LayoutInput, LayoutOutput, RequestedAxis, RunMode, compute_block_layout, compute_cached_layout,
    compute_flexbox_layout, compute_hidden_layout, compute_leaf_layout, compute_oof_layout,
    compute_oof_layout_for_area, compute_root_layout, round_layout,
};
use zenui_style::cascade::{ContainFlags, FixedPercent, FixedPx, MathLengthId};

/// [`CalcTaffyTree`] 节点索引校验错误（替代 `taffy/taffy_tree` 的 `TaffyError`，免除 `slotmap` 依赖）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CalcTreeError {
    /// 传入的节点 ID 不存在或代际已失效。
    Input(NodeId),
    /// 父节点 ID 不存在或代际已失效。
    Parent(NodeId),
    /// 子节点 ID 不存在或代际已失效。
    Child(NodeId),
}

impl fmt::Display for CalcTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Input(id) => write!(f, "invalid layout node {id:?}"),
            Self::Parent(id) => write!(f, "invalid parent layout node {id:?}"),
            Self::Child(id) => write!(f, "invalid child layout node {id:?}"),
        }
    }
}

pub(crate) type CalcTreeResult<T> = Result<T, CalcTreeError>;

#[path = "calc_tree_style.rs"]
mod calc_tree_style;
use self::calc_tree_style::{
    NodeStyleRef, block_children_margins_adjoin_own_edges, compute_replaced_leaf_layout,
};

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
    /// 对既有数学/百分比长度叠加固定像素偏移（供 `scrollbar-gutter` 预留槽宽与 `content-box` 扣减使用）。
    Offset {
        /// 基础 `px` 偏移（定点原始值）。
        base_px_raw: i32,
        /// 基础百分比比例（`100% = 1_000_000`）。
        percent_raw: i32,
        /// 若基础来自既有 `CalcArena` 条目则为 `Some(idx)`。
        inner_idx: Option<usize>,
        /// 求值结果是否非负夹紧。
        clamp_non_neg: bool,
    },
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
            CalcEntry::Offset {
                base_px_raw,
                percent_raw,
                inner_idx,
                clamp_non_neg,
            } => {
                let inner_val = match inner_idx {
                    Some(inner) => {
                        self.resolve(ptr::without_provenance::<()>((inner + 1) << 3), basis)
                    }
                    None => FixedPercent::from_raw(percent_raw).to_f32_ratio() * basis,
                };
                let v = inner_val + FixedPx::from_raw(base_px_raw).to_f32_px();
                if clamp_non_neg { v.max(0.0) } else { v }
            }
        };
        if result.is_finite() { result } else { 0.0 }
    }

    /// 对任意 Taffy [`taffy::prelude::LengthPercentage`] 叠加固定逻辑像素偏移（`delta_px`）。
    pub(crate) fn offset_length_percentage(
        &mut self,
        lp: taffy::prelude::LengthPercentage,
        delta_px: f32,
        clamp_non_neg: bool,
    ) -> taffy::prelude::LengthPercentage {
        if delta_px == 0.0 || !delta_px.is_finite() {
            return lp;
        }
        let raw = lp.into_raw();
        if raw.tag() == taffy::CompactLength::LENGTH_TAG {
            let v = raw.value() + delta_px;
            return taffy::prelude::LengthPercentage::length(if clamp_non_neg {
                v.max(0.0)
            } else {
                v
            });
        }
        let entry = if raw.tag() == taffy::CompactLength::PERCENT_TAG {
            CalcEntry::Offset {
                base_px_raw: FixedPx::from_f64_px(f64::from(delta_px)).raw(),
                percent_raw: FixedPercent::from_f64_percent(f64::from(raw.value()) * 100.0).raw(),
                inner_idx: None,
                clamp_non_neg,
            }
        } else if raw.is_plain_calc() {
            let inner_idx = ((raw.calc_value() as usize) >> 3).checked_sub(1);
            CalcEntry::Offset {
                base_px_raw: FixedPx::from_f64_px(f64::from(delta_px)).raw(),
                percent_raw: 0,
                inner_idx,
                clamp_non_neg,
            }
        } else {
            return lp;
        };
        taffy::prelude::LengthPercentage::calc(self.intern(entry))
    }

    /// 对显式确定的 Taffy [`taffy::prelude::Dimension`]（`Length`/`Percent`/`Calc`）叠加固定逻辑像素偏移；
    /// `Auto` 及固有尺寸关键字（`min-content`/`max-content`/`fit-content`/`stretch`/`content`）保持原样不变。
    pub(crate) fn offset_definite_dimension(
        &mut self,
        dim: taffy::prelude::Dimension,
        delta_px: f32,
        clamp_non_neg: bool,
    ) -> taffy::prelude::Dimension {
        if delta_px == 0.0 || !delta_px.is_finite() || dim.is_auto() {
            return dim;
        }
        let raw = dim.into_raw();
        if raw.tag() == taffy::CompactLength::LENGTH_TAG {
            let v = raw.value() + delta_px;
            return taffy::prelude::Dimension::length(if clamp_non_neg { v.max(0.0) } else { v });
        }
        let entry = if raw.tag() == taffy::CompactLength::PERCENT_TAG {
            CalcEntry::Offset {
                base_px_raw: FixedPx::from_f64_px(f64::from(delta_px)).raw(),
                percent_raw: FixedPercent::from_f64_percent(f64::from(raw.value()) * 100.0).raw(),
                inner_idx: None,
                clamp_non_neg,
            }
        } else if raw.is_plain_calc() {
            let inner_idx = ((raw.calc_value() as usize) >> 3).checked_sub(1);
            CalcEntry::Offset {
                base_px_raw: FixedPx::from_f64_px(f64::from(delta_px)).raw(),
                percent_raw: 0,
                inner_idx,
                clamp_non_neg,
            }
        } else {
            return dim;
        };
        taffy::prelude::Dimension::calc(self.intern(entry))
    }

    /// 对显式确定的 Taffy [`taffy::prelude::LengthPercentageAuto`]（`Length`/`Percent`/`Calc`）叠加固定逻辑像素偏移；
    /// `Auto` 及固有尺寸关键字保持原样不变。
    pub(crate) fn offset_definite_lpa(
        &mut self,
        lpa: taffy::prelude::LengthPercentageAuto,
        delta_px: f32,
        clamp_non_neg: bool,
    ) -> taffy::prelude::LengthPercentageAuto {
        if delta_px == 0.0 || !delta_px.is_finite() || lpa.is_auto() {
            return lpa;
        }
        let raw = lpa.into_raw();
        if raw.tag() == taffy::CompactLength::LENGTH_TAG {
            let v = raw.value() + delta_px;
            return taffy::prelude::LengthPercentageAuto::length(if clamp_non_neg {
                v.max(0.0)
            } else {
                v
            });
        }
        let entry = if raw.tag() == taffy::CompactLength::PERCENT_TAG {
            CalcEntry::Offset {
                base_px_raw: FixedPx::from_f64_px(f64::from(delta_px)).raw(),
                percent_raw: FixedPercent::from_f64_percent(f64::from(raw.value()) * 100.0).raw(),
                inner_idx: None,
                clamp_non_neg,
            }
        } else if raw.is_plain_calc() {
            let inner_idx = ((raw.calc_value() as usize) >> 3).checked_sub(1);
            CalcEntry::Offset {
                base_px_raw: FixedPx::from_f64_px(f64::from(delta_px)).raw(),
                percent_raw: 0,
                inner_idx,
                clamp_non_neg,
            }
        } else {
            return lpa;
        };
        taffy::prelude::LengthPercentageAuto::calc(self.intern(entry))
    }

    /// 递归把旧 `CalcArena` 中索引为 `idx` 的条目迁入新表并返回新条目索引。
    fn compact_entry(&self, new_arena: &mut CalcArena, idx: usize) -> Option<usize> {
        let &entry = self.entries.get(idx)?;
        let remapped = match entry {
            CalcEntry::Linear { .. } | CalcEntry::Math(_) => entry,
            CalcEntry::Offset {
                base_px_raw,
                percent_raw,
                inner_idx,
                clamp_non_neg,
            } => {
                let new_inner = match inner_idx {
                    Some(inner) => Some(self.compact_entry(new_arena, inner)?),
                    None => None,
                };
                CalcEntry::Offset {
                    base_px_raw,
                    percent_raw,
                    inner_idx: new_inner,
                    clamp_non_neg,
                }
            }
        };
        let ptr = new_arena.intern(remapped);
        ((ptr as usize) >> 3).checked_sub(1)
    }

    fn remap_calc_ptr(&self, new_arena: &mut CalcArena, ptr: *const ()) -> *const () {
        let Some(old_idx) = ((ptr as usize) >> 3).checked_sub(1) else {
            return ptr;
        };
        match self.compact_entry(new_arena, old_idx) {
            Some(new_idx) => ptr::without_provenance::<()>((new_idx + 1) << 3),
            None => ptr,
        }
    }

    pub(crate) fn remap_lp(&self, new_arena: &mut CalcArena, lp: &mut LengthPercentage) {
        let raw = lp.into_raw();
        if raw.is_plain_calc() {
            *lp = LengthPercentage::calc(self.remap_calc_ptr(new_arena, raw.calc_value()));
        }
    }

    pub(crate) fn remap_lpa(&self, new_arena: &mut CalcArena, lpa: &mut LengthPercentageAuto) {
        let raw = lpa.into_raw();
        if raw.is_plain_calc() {
            *lpa = LengthPercentageAuto::calc(self.remap_calc_ptr(new_arena, raw.calc_value()));
        }
    }

    pub(crate) fn remap_dim(&self, new_arena: &mut CalcArena, dim: &mut Dimension) {
        let raw = dim.into_raw();
        if raw.is_plain_calc() {
            *dim = Dimension::calc(self.remap_calc_ptr(new_arena, raw.calc_value()));
        }
    }

    #[cfg(feature = "css-grid")]
    fn remap_track(&self, new_arena: &mut CalcArena, track: &mut TrackSizingFunction) {
        let min_raw = track.min.into_raw();
        if min_raw.is_plain_calc() {
            track.min =
                MinTrackSizingFunction::calc(self.remap_calc_ptr(new_arena, min_raw.calc_value()));
        }
        let max_raw = track.max.into_raw();
        if max_raw.is_plain_calc() {
            track.max =
                MaxTrackSizingFunction::calc(self.remap_calc_ptr(new_arena, max_raw.calc_value()));
        } else if max_raw.is_fit_content_calc() {
            track.max = MaxTrackSizingFunction::fit_content_calc(
                self.remap_calc_ptr(new_arena, max_raw.calc_value()),
            );
        }
    }

    /// 把单份 `taffy::Style` 内的全部 calc 标签指针重映射到紧凑新表。
    pub(crate) fn remap_style(&self, new_arena: &mut CalcArena, style: &mut Style) {
        self.remap_dim(new_arena, &mut style.size.width);
        self.remap_dim(new_arena, &mut style.size.height);
        self.remap_lpa(new_arena, &mut style.min_size.width);
        self.remap_lpa(new_arena, &mut style.min_size.height);
        self.remap_lpa(new_arena, &mut style.max_size.width);
        self.remap_lpa(new_arena, &mut style.max_size.height);
        self.remap_lpa(new_arena, &mut style.margin.left);
        self.remap_lpa(new_arena, &mut style.margin.right);
        self.remap_lpa(new_arena, &mut style.margin.top);
        self.remap_lpa(new_arena, &mut style.margin.bottom);
        self.remap_lpa(new_arena, &mut style.inset.left);
        self.remap_lpa(new_arena, &mut style.inset.right);
        self.remap_lpa(new_arena, &mut style.inset.top);
        self.remap_lpa(new_arena, &mut style.inset.bottom);
        self.remap_lp(new_arena, &mut style.padding.left);
        self.remap_lp(new_arena, &mut style.padding.right);
        self.remap_lp(new_arena, &mut style.padding.top);
        self.remap_lp(new_arena, &mut style.padding.bottom);
        self.remap_lp(new_arena, &mut style.border.left);
        self.remap_lp(new_arena, &mut style.border.right);
        self.remap_lp(new_arena, &mut style.border.top);
        self.remap_lp(new_arena, &mut style.border.bottom);
        self.remap_lp(new_arena, &mut style.gap.width);
        self.remap_lp(new_arena, &mut style.gap.height);
        self.remap_dim(new_arena, &mut style.flex_basis);
        #[cfg(feature = "css-grid")]
        {
            for comp in style
                .grid_template_rows
                .iter_mut()
                .chain(style.grid_template_columns.iter_mut())
            {
                match comp {
                    GridTemplateComponent::Single(track) => self.remap_track(new_arena, track),
                    GridTemplateComponent::Repeat(rep) => {
                        for track in &mut rep.tracks {
                            self.remap_track(new_arena, track);
                        }
                    }
                }
            }
            for track in style
                .grid_auto_rows
                .iter_mut()
                .chain(style.grid_auto_columns.iter_mut())
            {
                self.remap_track(new_arena, track);
            }
        }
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
    // 快路径：大多数容器全部子项 `order == 0` 或已单调非降序，零堆分配直接返回 `None`。
    let mut prev_order: Option<i32> = None;
    let mut sorted = true;
    for &item in items {
        if let Some(order) = in_flow_order(item) {
            if let Some(prev) = prev_order
                && prev > order
            {
                sorted = false;
                break;
            }
            prev_order = Some(order);
        }
    }
    if sorted {
        return None;
    }
    let mut in_flow: Vec<(usize, i32, T)> = Vec::with_capacity(items.len());
    for (idx, &item) in items.iter().enumerate() {
        if let Some(order) = in_flow_order(item) {
            in_flow.push((idx, order, item));
        }
    }
    let slots: Vec<usize> = in_flow.iter().map(|&(idx, _, _)| idx).collect();
    crate::sort_util::sort_by_u64_key(&mut in_flow, |&(_, order, _)| {
        u64::from(crate::sort_util::i32_order_key(order))
    });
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
    /// 元素声明了非 `none` 变换/滤镜/包含隔离时，同时成为 `position: absolute` 与 `position: fixed` 的包含块。
    establishes_fixed_cb: bool,
    /// 元素因 `will-change: position` 等额外成为 `position: absolute` 包含块（不拦截 `position: fixed`）。
    establishes_abs_cb: bool,
    /// CSS `contain` 位标志（驱动 `size` / `inline-size` 尺寸隔离与 `layout` 基线抑制）。
    contain: ContainFlags,
    children: Vec<NodeId>,
    /// Flex/Grid 容器在存在需要重排的流内 `order` 子项时的稳定重排视图；为空时直接借用 `children`（零分配）。
    ordered_children: Option<Vec<NodeId>>,
    hoisted_children: Vec<NodeId>,
    /// 当前托管本节点的包含块（与包含块的 `hoisted_children` 互为双射，防止隐藏/删除留下悬空 `NodeId`）。
    hoisted_by: Option<NodeId>,
    parent: Option<NodeId>,
    unrounded_layout: Layout,
    final_layout: Layout,
    #[cfg(feature = "css-grid")]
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
    /// 全树所有槽位 `hoisted_children` 的总条目数（供 `hoisted_bases` 在无脱离流定位节点时 O(1) 短路）。
    hoisted_total_count: usize,
}

impl<NodeContext> Default for CalcTaffyTree<NodeContext> {
    fn default() -> Self {
        Self::new()
    }
}

type MeasureCallback<'b, NodeContext> = &'b mut dyn FnMut(
    LayoutInput,
    NodeId,
    Option<&mut NodeContext>,
    &Style,
    &CalcArena,
) -> LayoutOutput;

impl<NodeContext> CalcTaffyTree<NodeContext> {
    /// 创建空布局树。
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            calcs: CalcArena::default(),
            hoisted_total_count: 0,
        }
    }

    /// 全树当前被包含块托管的脱离流定位节点总数。
    pub(crate) const fn total_hoisted_count(&self) -> usize {
        self.hoisted_total_count
    }

    /// 可变访问本树的 `calc()` 驻留表，用于在构建 `Style` 时驻留数学长度。
    pub(crate) fn calcs_mut(&mut self) -> &mut CalcArena {
        &mut self.calcs
    }

    /// 当前 `calc()` 驻留表条目数量。
    pub(crate) fn calc_arena_len(&self) -> usize {
        self.calcs.len()
    }

    /// 在线紧凑回收 `CalcArena`：仅保留活跃节点与外部样式元数据仍在引用的 calc 条目并原子重映射句柄。
    pub(crate) fn compact_calc_arena(
        &mut self,
        remap_external: impl FnOnce(&CalcArena, &mut CalcArena),
    ) {
        let mut new_arena = CalcArena::default();
        for slot in &mut self.slots {
            if slot.live {
                self.calcs.remap_style(&mut new_arena, &mut slot.style);
            }
        }
        remap_external(&self.calcs, &mut new_arena);
        self.calcs = new_arena;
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

    fn slot(&self, id: NodeId) -> CalcTreeResult<&NodeSlot<NodeContext>> {
        let idx = self.slot_index(id).ok_or(CalcTreeError::Input(id))?;
        Ok(&self.slots[idx])
    }

    fn alloc_slot(&mut self, style: Style, context: Option<NodeContext>) -> NodeId {
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index];
            slot.generation = slot.generation.wrapping_add(1).max(1);
            slot.live = true;
            slot.style = style;
            slot.order = 0;
            slot.establishes_fixed_cb = false;
            slot.establishes_abs_cb = false;
            slot.contain = ContainFlags::NONE;
            slot.children.clear();
            slot.ordered_children = None;
            slot.hoisted_children.clear();
            slot.hoisted_by = None;
            slot.parent = None;
            slot.unrounded_layout = Layout::new();
            slot.final_layout = Layout::new();
            #[cfg(feature = "css-grid")]
            {
                slot.detailed_layout_info = DetailedLayoutInfo::None;
            }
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
                establishes_fixed_cb: false,
                establishes_abs_cb: false,
                contain: ContainFlags::NONE,
                children: Vec::new(),
                ordered_children: None,
                hoisted_children: Vec::new(),
                hoisted_by: None,
                parent: None,
                unrounded_layout: Layout::new(),
                final_layout: Layout::new(),
                #[cfg(feature = "css-grid")]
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
        self.hoisted_total_count = self.hoisted_total_count.saturating_sub(prev.len());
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
            let before = self.slots[old_cb_idx].hoisted_children.len();
            self.slots[old_cb_idx]
                .hoisted_children
                .retain(|&c| c != child_id);
            let removed = before.saturating_sub(self.slots[old_cb_idx].hoisted_children.len());
            self.hoisted_total_count = self.hoisted_total_count.saturating_sub(removed);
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
                let before = self.slots[old_cb_idx].hoisted_children.len();
                self.slots[old_cb_idx]
                    .hoisted_children
                    .retain(|&c| c != child);
                let removed = before.saturating_sub(self.slots[old_cb_idx].hoisted_children.len());
                self.hoisted_total_count = self.hoisted_total_count.saturating_sub(removed);
            }
            self.slots[child_idx].hoisted_by = Some(cb_id);
            if !self.slots[cb_idx].hoisted_children.contains(&child) {
                self.slots[cb_idx].hoisted_children.push(child);
                self.hoisted_total_count += 1;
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
        #[cfg(feature = "css-grid")]
        let reorderable = matches!(
            self.slots[parent_idx].style.display,
            Display::Flex | Display::Grid
        );
        #[cfg(not(feature = "css-grid"))]
        let reorderable = matches!(self.slots[parent_idx].style.display, Display::Flex);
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
    pub(crate) fn new_leaf(&mut self, style: Style) -> CalcTreeResult<NodeId> {
        Ok(self.alloc_slot(style, None))
    }

    /// 创建带测量上下文的叶节点。
    pub(crate) fn new_leaf_with_context(
        &mut self,
        style: Style,
        context: NodeContext,
    ) -> CalcTreeResult<NodeId> {
        Ok(self.alloc_slot(style, Some(context)))
    }

    /// 创建容器节点并挂载给定子列表。
    pub(crate) fn new_with_children(
        &mut self,
        style: Style,
        children: &[NodeId],
    ) -> CalcTreeResult<NodeId> {
        for &child in children {
            if self.slot_index(child).is_none() {
                return Err(CalcTreeError::Child(child));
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
    pub(crate) fn style(&self, node: NodeId) -> CalcTreeResult<&Style> {
        Ok(&self.slot(node)?.style)
    }

    /// 替换节点样式并沿祖先链清空布局缓存。
    pub(crate) fn set_style(&mut self, node: NodeId, style: Style) -> CalcTreeResult<()> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Input(node))?;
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
    pub(crate) fn set_order(&mut self, node: NodeId, order: i32) -> CalcTreeResult<bool> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Input(node))?;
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

    /// 标记节点是否作为 `position: fixed` / `position: absolute` 的变换/滤镜/包含隔离包含块。
    ///
    /// 仅当状态变化时标脏当前节点与祖先链并返回 `Ok(true)`。
    pub(crate) fn set_establishes_fixed_cb(
        &mut self,
        node: NodeId,
        establishes: bool,
    ) -> CalcTreeResult<bool> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Input(node))?;
        if self.slots[idx].establishes_fixed_cb == establishes {
            return Ok(false);
        }
        self.slots[idx].establishes_fixed_cb = establishes;
        self.mark_dirty_idx(idx);
        Ok(true)
    }

    /// 同步节点的 `contain` 位标志，仅当影响布局的位（`size`/`inline-size` 尺寸隔离与 `layout` 基线抑制）变化时标脏。
    pub(crate) fn set_contain_flags(
        &mut self,
        node: NodeId,
        contain: ContainFlags,
    ) -> CalcTreeResult<bool> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Input(node))?;
        let prev = self.slots[idx].contain;
        if prev == contain {
            return Ok(false);
        }
        self.slots[idx].contain = contain;
        let layout_changed = prev.size() != contain.size()
            || prev.inline_size() != contain.inline_size()
            || prev.suppresses_baseline() != contain.suppresses_baseline();
        if layout_changed {
            self.mark_dirty_idx(idx);
        }
        Ok(layout_changed)
    }

    /// 标记节点是否额外作为 `position: absolute` 包含块（例如 `will-change: position`）。
    pub(crate) fn set_establishes_abs_cb(
        &mut self,
        node: NodeId,
        establishes: bool,
    ) -> CalcTreeResult<bool> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Input(node))?;
        if self.slots[idx].establishes_abs_cb == establishes {
            return Ok(false);
        }
        self.slots[idx].establishes_abs_cb = establishes;
        self.mark_dirty_idx(idx);
        Ok(true)
    }

    /// 原子同步节点的定位包含块与 `contain` 布局标志。
    pub(crate) fn set_layout_roles(
        &mut self,
        node: NodeId,
        establishes_fixed_cb: bool,
        establishes_abs_cb: bool,
        contain: ContainFlags,
    ) -> CalcTreeResult<bool> {
        let fixed_changed = self.set_establishes_fixed_cb(node, establishes_fixed_cb)?;
        let abs_changed = self.set_establishes_abs_cb(node, establishes_abs_cb)?;
        let contain_changed = self.set_contain_flags(node, contain)?;
        Ok(fixed_changed || abs_changed || contain_changed)
    }

    /// 查询节点是否因声明非 `none` 变换、滤镜或隔离而成为 `position: fixed` 包含块。
    pub(crate) fn establishes_fixed_cb(&self, node: NodeId) -> bool {
        self.slot_index(node)
            .is_some_and(|idx| self.slots[idx].establishes_fixed_cb)
    }

    /// 读取用于布局与绘制的子节点序列（Flex/Grid 容器含非零 `order` 时按稳定重排序，否则为 DOM 序）。
    pub(crate) fn layout_children(&self, node: NodeId) -> CalcTreeResult<&[NodeId]> {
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
    ) -> CalcTreeResult<()> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Input(node))?;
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
    pub(crate) fn children(&self, node: NodeId) -> CalcTreeResult<Vec<NodeId>> {
        Ok(self.slot(node)?.children.clone())
    }

    /// 借用节点直接子列表切片（只读遍历零堆分配）。
    pub(crate) fn children_slice(&self, node: NodeId) -> CalcTreeResult<&[NodeId]> {
        Ok(&self.slot(node)?.children)
    }

    /// 读取该包含块托管的绝对定位后代列表。
    pub(crate) fn hoisted_children(&self, node: NodeId) -> CalcTreeResult<&[NodeId]> {
        Ok(&self.slot(node)?.hoisted_children)
    }

    /// 读取当前托管 `node` 的包含块（与 [`Self::hoisted_children`] 互为双射）。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(crate) fn hoisted_by(&self, node: NodeId) -> Option<NodeId> {
        let idx = self.slot_index(node)?;
        self.slots[idx].hoisted_by
    }

    /// 替换容器的子节点列表。
    pub(crate) fn set_children(&mut self, node: NodeId, children: &[NodeId]) -> CalcTreeResult<()> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Parent(node))?;
        for &child in children {
            if self.slot_index(child).is_none() {
                return Err(CalcTreeError::Child(child));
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
    pub(crate) fn remove(&mut self, node: NodeId) -> CalcTreeResult<NodeId> {
        let idx = self.slot_index(node).ok_or(CalcTreeError::Input(node))?;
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
    pub(crate) fn layout(&self, node: NodeId) -> CalcTreeResult<&Layout> {
        Ok(&self.slot(node)?.final_layout)
    }

    fn mark_dirty_idx(&mut self, start_idx: usize) {
        let mut idx = start_idx;
        loop {
            match self.slots[idx].cache.clear() {
                // 替换叶子（如 `<image>`）绕过 `compute_cached_layout`，自身缓存恒为空；
                // 起点为 `AlreadyEmpty` 时仍必须继续清理父级容器缓存，祖先均参与缓存故遇空即可早停。
                ClearState::AlreadyEmpty if idx != start_idx => break,
                ClearState::AlreadyEmpty | ClearState::Cleared => {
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
        mut measure_function: MeasureFn,
    ) -> CalcTreeResult<()>
    where
        MeasureFn: FnMut(
            LayoutInput,
            NodeId,
            Option<&mut NodeContext>,
            &Style,
            &CalcArena,
        ) -> LayoutOutput,
    {
        self.compute_layout_inner(root, available_space, None, &mut measure_function)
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
        mut measure_function: MeasureFn,
    ) -> CalcTreeResult<()>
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
            &mut measure_function,
        )
    }

    fn compute_layout_inner(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        fixed_icb: Option<(Size<f32>, TaffyDirection)>,
        measure_function: MeasureCallback<'_, NodeContext>,
    ) -> CalcTreeResult<()> {
        let root_idx = self.slot_index(root).ok_or(CalcTreeError::Input(root))?;
        if let Some(icb) = fixed_icb
            && self.slots[root_idx].last_fixed_icb != Some(icb)
        {
            self.mark_dirty_idx(root_idx);
            // 视口 ICB 变更时沿祖先链标脏全部挂接在根节点的 `position: fixed` / 根绝对定位后代，
            // 确保位于定宽侧栏等未变子树内的固定定位元素能重新冒泡并按新视口 ICB 重排。
            let hoisted = self.slots[root_idx].hoisted_children.clone();
            for child in hoisted {
                if let Some(cidx) = self.slot_index(child) {
                    self.mark_dirty_idx(cidx);
                }
            }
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
            hide_children_of: None,
            block_adjoining_edges: taffy::Line::FALSE,
            measure_function,
        };
        compute_root_layout(&mut view, root, available_space);
        round_layout(&mut view, root);
        Ok(())
    }
}

struct CalcTaffyView<'a, 'b, NodeContext> {
    tree: &'a mut CalcTaffyTree<NodeContext>,
    root_id: Option<NodeId>,
    root_available_space: Size<AvailableSpace>,
    fixed_icb: Option<Size<f32>>,
    fixed_icb_direction: TaffyDirection,
    in_fixed_icb_pass: bool,
    fixed_icb_style: Style,
    /// `contain: size` / `inline-size` 空盒探测期间临时将目标节点的子节点视为空列表。
    hide_children_of: Option<NodeId>,
    /// 当前外层块容器的边缘外边距贴合标记，供替换叶子 `height: stretch` 精确对齐 `resolve_stretch_height`。
    block_adjoining_edges: taffy::Line<bool>,
    measure_function: MeasureCallback<'b, NodeContext>,
}

impl<NodeContext> CalcTaffyView<'_, '_, NodeContext> {
    fn slot_idx(&self, id: NodeId) -> usize {
        self.tree
            .slot_index(id)
            .expect("layout pass only visits live nodes")
    }

    fn node_style_ref(&self, node_id: NodeId) -> NodeStyleRef<'_> {
        if self.in_fixed_icb_pass && Some(node_id) == self.root_id {
            return NodeStyleRef::plain(&self.fixed_icb_style);
        }
        let idx = self.slot_idx(node_id);
        let slot = &self.tree.slots[idx];
        let claims = ContainingBlockClaims {
            absolute: slot.style.position.is_positioned()
                || slot.establishes_fixed_cb
                || slot.establishes_abs_cb,
            fixed: slot.establishes_fixed_cb,
        };
        NodeStyleRef::new(&slot.style, claims)
    }

    fn layout_container(
        &mut self,
        node_id: NodeId,
        display_mode: Display,
        inputs: LayoutInput,
        block_ctx: Option<&mut BlockContext<'_>>,
    ) -> LayoutOutput {
        let prev = self.block_adjoining_edges;
        self.block_adjoining_edges = if display_mode == Display::Block {
            let idx = self.slot_idx(node_id);
            block_children_margins_adjoin_own_edges(
                &self.tree.slots[idx].style,
                inputs,
                &self.tree.calcs,
            )
        } else {
            taffy::Line::FALSE
        };
        let out = match display_mode {
            Display::Block => compute_block_layout(self, node_id, inputs, block_ctx),
            Display::FlowRoot => compute_block_layout(self, node_id, inputs, None),
            Display::Flex => compute_flexbox_layout(self, node_id, inputs),
            #[cfg(feature = "css-grid")]
            Display::Grid => compute_grid_layout(self, node_id, inputs),
            Display::None => LayoutOutput::HIDDEN,
        };
        self.block_adjoining_edges = prev;
        out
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
        // 无文本替换叶子（如 `<image>`）绕过 `compute_cached_layout` 与 `compute_leaf_layout`：
        // 单源算术耗时极低且依赖外层 `block_adjoining_edges`，直接求值可杜绝陈旧缓存与双重裁决；
        // 其 `contain: size | inline-size` 固有轴抑制已在构建阶段写入样式且无子节点可隐藏。
        let fast_idx = self.slot_idx(node_id);
        let fast_slot = &self.tree.slots[fast_idx];
        if fast_slot.children.is_empty()
            && fast_slot.style.is_compressible_replaced()
            && fast_slot.context.is_none()
        {
            if fast_slot.style.display == Display::None {
                self.tree.clear_hoisted_children_idx(fast_idx);
                self.tree.detach_hoisted_idx(fast_idx);
                return compute_hidden_layout(self, node_id);
            }
            if inputs.run_mode == RunMode::PerformLayout {
                self.tree.clear_hoisted_children_idx(fast_idx);
            }
            return compute_replaced_leaf_layout(
                inputs,
                &self.tree.slots[fast_idx].style,
                &self.tree.calcs,
                self.block_adjoining_edges,
            );
        }
        compute_cached_layout(self, node_id, inputs, |view, node_id, inputs| {
            let idx = view.slot_idx(node_id);
            let display_mode = view.tree.slots[idx].style.display;
            let has_children = !view.tree.slots[idx].children.is_empty();
            let contain = view.tree.slots[idx].contain;
            if display_mode == Display::None {
                view.tree.clear_hoisted_children_idx(idx);
                view.tree.detach_hoisted_idx(idx);
                return compute_hidden_layout(view, node_id);
            }
            // 任意包含块在 `PerformLayout` 缓存未命中并即将重排子节点前，沿每个已托管 OOF 后代
            // 的祖先链向上清缓存至本包含块（不含本节点），确保定宽缓存子树内的 `position: absolute` /
            // `position: fixed` 后代在非根包含块尺寸变化时同样重新冒泡并按新包含块重排。
            if inputs.run_mode == RunMode::PerformLayout
                && has_children
                && !view.tree.slots[idx].hoisted_children.is_empty()
            {
                let hoisted = view.tree.slots[idx].hoisted_children.clone();
                for child in hoisted {
                    let start_cidx = view.tree.slot_index(child);
                    let mut cur = start_cidx;
                    while let Some(cidx) = cur {
                        if cidx == idx {
                            break;
                        }
                        let state = view.tree.slots[cidx].cache.clear();
                        if matches!(state, ClearState::AlreadyEmpty) && Some(cidx) != start_cidx {
                            break;
                        }
                        cur = view.tree.slots[cidx]
                            .parent
                            .and_then(|p| view.tree.slot_index(p));
                    }
                }
            }
            let compute_as_empty = |view: &mut Self, axis: RequestedAxis| -> LayoutOutput {
                let empty_inputs = LayoutInput {
                    run_mode: RunMode::ComputeSize,
                    axis,
                    vertical_margins_are_collapsible: taffy::Line::FALSE,
                    ..inputs
                };
                if !has_children {
                    let slot = &view.tree.slots[view.slot_idx(node_id)];
                    let calcs = &view.tree.calcs;
                    return compute_leaf_layout(
                        empty_inputs,
                        &slot.style,
                        |val, basis| calcs.resolve(val, basis),
                        |_known, _avail| Size::ZERO,
                    );
                }
                let prev_hidden = view.hide_children_of;
                view.hide_children_of = Some(node_id);
                let out = view.layout_container(node_id, display_mode, empty_inputs, None);
                view.hide_children_of = prev_hidden;
                out
            };

            let mut output = if contain.size() {
                let empty_out = compute_as_empty(view, RequestedAxis::Both);
                if inputs.run_mode == RunMode::ComputeSize {
                    let mut out = empty_out;
                    if contain.suppresses_baseline() {
                        out.baselines = LayoutOutput::HIDDEN.baselines;
                    }
                    return out;
                }
                let mut constrained = inputs;
                constrained.known_dimensions = Size {
                    width: Some(empty_out.size.width),
                    height: Some(empty_out.size.height),
                };
                let mut out = if has_children {
                    view.layout_container(node_id, display_mode, constrained, block_ctx)
                } else {
                    view.tree.clear_hoisted_children_idx(idx);
                    let slot = &mut view.tree.slots[idx];
                    (view.measure_function)(
                        constrained,
                        node_id,
                        slot.context.as_mut(),
                        &slot.style,
                        &view.tree.calcs,
                    )
                };
                out.size = empty_out.size;
                out
            } else if contain.inline_size() {
                let empty_out = compute_as_empty(view, RequestedAxis::Horizontal);
                let contained_w = empty_out.size.width;
                if inputs.run_mode == RunMode::ComputeSize
                    && inputs.axis == RequestedAxis::Horizontal
                {
                    let mut out = empty_out;
                    if contain.suppresses_baseline() {
                        out.baselines = LayoutOutput::HIDDEN.baselines;
                    }
                    return out;
                }
                let mut constrained = inputs;
                constrained.known_dimensions.width = Some(contained_w);
                let mut out = if has_children {
                    view.layout_container(node_id, display_mode, constrained, block_ctx)
                } else {
                    if constrained.run_mode == RunMode::PerformLayout {
                        view.tree.clear_hoisted_children_idx(idx);
                    }
                    let slot = &mut view.tree.slots[idx];
                    (view.measure_function)(
                        constrained,
                        node_id,
                        slot.context.as_mut(),
                        &slot.style,
                        &view.tree.calcs,
                    )
                };
                out.size.width = contained_w;
                out
            } else if has_children {
                view.layout_container(node_id, display_mode, inputs, block_ctx)
            } else {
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
            };
            if contain.suppresses_baseline() {
                output.baselines = LayoutOutput::HIDDEN.baselines;
            }
            if inputs.run_mode == RunMode::PerformLayout {
                let prev_adjoining = view.block_adjoining_edges;
                view.block_adjoining_edges = taffy::Line::FALSE;
                let slot_idx = view.slot_idx(node_id);
                let claims = view.node_style_ref(node_id).is_containing_block();
                let custom_cb = claims.fixed
                    || (claims.absolute
                        && !view.tree.slots[slot_idx].style.position.is_positioned());
                if custom_cb {
                    if let Some(area) = output.oof_positioning_area {
                        view.clear_hoisted_children(node_id);
                        if !output.oof_candidates.is_empty() {
                            // 固定包含块（变换/滤镜/`contain: layout|paint`/`will-change`）同时认领
                            // `absolute` 与 `fixed`；纯 `will-change: position` 仅认领 `absolute`
                            // 并放行 `fixed` 继续冒泡至外层包含块或视口 ICB。
                            let direction = view.tree.slots[view.slot_idx(node_id)].style.direction;
                            let mut candidates = output.oof_candidates.take();
                            while !candidates.is_empty() {
                                let result = compute_oof_layout_for_area(
                                    view,
                                    node_id,
                                    candidates.as_slice(),
                                    area,
                                    direction,
                                    claims,
                                );
                                view.add_hoisted_children(node_id, &result.hoisted);
                                if result.hoisted.is_empty() {
                                    output.oof_candidates = result.unclaimed;
                                    break;
                                }
                                candidates = result.unclaimed;
                            }
                        }
                    }
                } else {
                    compute_oof_layout(view, node_id, &mut output);
                }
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
                        if fixed_res.hoisted.is_empty() && abs_res.hoisted.is_empty() {
                            output.oof_candidates = abs_res.unclaimed;
                            break;
                        }
                        candidates = abs_res.unclaimed;
                    }
                }
                view.block_adjoining_edges = prev_adjoining;
            }
            output
        })
    }
}

impl<NodeContext> TraversePartialTree for CalcTaffyView<'_, '_, NodeContext> {
    type ChildIter<'a>
        = std::iter::Copied<std::slice::Iter<'a, NodeId>>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_> {
        if self.hide_children_of == Some(parent_node_id) {
            return [].iter().copied();
        }
        let idx = self.slot_idx(parent_node_id);
        let slot = &self.tree.slots[idx];
        slot.ordered_children
            .as_deref()
            .unwrap_or(&slot.children)
            .iter()
            .copied()
    }

    fn child_count(&self, parent_node_id: NodeId) -> usize {
        if self.hide_children_of == Some(parent_node_id) {
            return 0;
        }
        let idx = self.slot_idx(parent_node_id);
        let slot = &self.tree.slots[idx];
        slot.ordered_children
            .as_deref()
            .unwrap_or(&slot.children)
            .len()
    }

    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId {
        debug_assert_ne!(self.hide_children_of, Some(parent_node_id));
        let idx = self.slot_idx(parent_node_id);
        let slot = &self.tree.slots[idx];
        slot.ordered_children.as_deref().unwrap_or(&slot.children)[child_index]
    }
}

impl<NodeContext> TraverseTree for CalcTaffyView<'_, '_, NodeContext> {}

impl<NodeContext> LayoutPartialTree for CalcTaffyView<'_, '_, NodeContext> {
    type CoreContainerStyle<'a>
        = NodeStyleRef<'a>
    where
        Self: 'a;

    type CustomIdent = String;

    fn get_core_container_style(&self, node_id: NodeId) -> Self::CoreContainerStyle<'_> {
        self.node_style_ref(node_id)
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

impl<NodeContext> LayoutContainingBlock for CalcTaffyView<'_, '_, NodeContext> {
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

    #[cfg(feature = "css-grid")]
    fn get_detailed_layout_info(&self, node_id: NodeId) -> &DetailedLayoutInfo {
        if self.in_fixed_icb_pass && Some(node_id) == self.root_id {
            return &DetailedLayoutInfo::None;
        }
        let idx = self.slot_idx(node_id);
        &self.tree.slots[idx].detailed_layout_info
    }
}

impl<NodeContext> CacheTree for CalcTaffyView<'_, '_, NodeContext> {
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

impl<NodeContext> LayoutBlockContainer for CalcTaffyView<'_, '_, NodeContext> {
    type BlockContainerStyle<'a>
        = NodeStyleRef<'a>
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_block_container_style(&self, node_id: NodeId) -> Self::BlockContainerStyle<'_> {
        self.node_style_ref(node_id)
    }

    fn get_block_child_style(&self, child_node_id: NodeId) -> Self::BlockItemStyle<'_> {
        let idx = self.slot_idx(child_node_id);
        &self.tree.slots[idx].style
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

impl<NodeContext> LayoutFlexboxContainer for CalcTaffyView<'_, '_, NodeContext> {
    type FlexboxContainerStyle<'a>
        = NodeStyleRef<'a>
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node_id: NodeId) -> Self::FlexboxContainerStyle<'_> {
        self.node_style_ref(node_id)
    }

    fn get_flexbox_child_style(&self, child_node_id: NodeId) -> Self::FlexboxItemStyle<'_> {
        let idx = self.slot_idx(child_node_id);
        &self.tree.slots[idx].style
    }
}

#[cfg(feature = "css-grid")]
impl<NodeContext> LayoutGridContainer for CalcTaffyView<'_, '_, NodeContext> {
    type GridContainerStyle<'a>
        = NodeStyleRef<'a>
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: NodeId) -> Self::GridContainerStyle<'_> {
        self.node_style_ref(node_id)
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

impl<NodeContext> RoundTree for CalcTaffyView<'_, '_, NodeContext> {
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
#[path = "calc_tree_tests.rs"]
mod tests;
