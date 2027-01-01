//! 视口 2D 均匀空间网格（支持 O(K) 写时复制局部更新与微型场景零分配快路径）。
//!
//! 供 `DisplayList`、`PaintCache::diff` 与 damage-closed 局部编码共用：
//! - 条目数 ≤ 32 的小场景直接走零分配线性快路径；
//! - 常规与千/万节点场景按 128px 逻辑网格分桶，仅对非空单元格以精确容量分配一次，
//!   增量更新时足迹未变零分配，足迹变更仅按需写时复制受影响单元格。

use std::sync::Arc;

use crate::layout::geometry::{Rect, Viewport};

use super::incremental::effective_paint_bounds;
use super::intersect_rect;
use super::paint_record::PagedItems;
use super::property_tree::PropertyTrees;

/// 2D 空间网格单元格边长（逻辑像素）。
const GRID_CELL_SIZE: f32 = 128.0;
/// 单个展示项跨超过此格数时归入 `overflow` 列表，避免全屏背景重复写入数百个网格单元。
const MAX_CELLS_PER_ITEM: u32 = 16;
/// 微型场景阈值：不超过此条目数时跳过网格建表，避免小窗口每帧产生单元格堆分配。
const SMALL_LINEAR_GRID_THRESHOLD: usize = 32;

/// 单个条目在 2D 网格中的覆盖足迹。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridFootprint {
    Empty,
    Cells { x0: u32, y0: u32, x1: u32, y1: u32 },
    Overflow,
}

/// 视口上的 2D 均匀空间网格（每个非空单元格独立 `Arc<Vec<u32>>`，支持 O(K) COW 局部更新；
/// 条目数 ≤ 32 的微型场景走零分配线性快路径，免去小窗口每帧建格开销）。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SpatialGrid {
    width: f32,
    height: f32,
    cols: u32,
    rows: u32,
    linear_small: bool,
    cells: Vec<Option<Arc<Vec<u32>>>>,
    overflow: Option<Arc<Vec<u32>>>,
}

impl SpatialGrid {
    pub(crate) fn build(viewport: Viewport, items: &PagedItems, pt: &PropertyTrees) -> Self {
        let width = viewport.width().max(0.0);
        let height = viewport.height().max(0.0);
        if items.len() <= SMALL_LINEAR_GRID_THRESHOLD {
            return Self {
                width,
                height,
                cols: 0,
                rows: 0,
                linear_small: true,
                cells: Vec::new(),
                overflow: None,
            };
        }
        let cols = if width > 0.0 {
            (width / GRID_CELL_SIZE).ceil().clamp(1.0, 256.0) as u32
        } else {
            1
        };
        let rows = if height > 0.0 {
            (height / GRID_CELL_SIZE).ceil().clamp(1.0, 256.0) as u32
        } else {
            1
        };
        let cell_count = (cols * rows) as usize;
        let mut counts = vec![0_u32; cell_count];
        let mut overflow_count = 0_usize;
        let mut footprints = Vec::with_capacity(items.len());
        for item in items.iter() {
            let bounds = effective_paint_bounds(pt, item);
            let fp = Self::footprint_for(width, height, cols, rows, bounds);
            footprints.push(fp);
            match fp {
                GridFootprint::Empty => {}
                GridFootprint::Overflow => overflow_count += 1,
                GridFootprint::Cells { x0, y0, x1, y1 } => {
                    for cy in y0..=y1 {
                        let row_off = (cy * cols) as usize;
                        for cx in x0..=x1 {
                            counts[row_off + cx as usize] += 1;
                        }
                    }
                }
            }
        }
        let mut raw_cells: Vec<Option<Vec<u32>>> = counts
            .into_iter()
            .map(|c| (c > 0).then(|| Vec::with_capacity(c as usize)))
            .collect();
        let mut raw_overflow = (overflow_count > 0).then(|| Vec::with_capacity(overflow_count));
        for (idx, fp) in footprints.into_iter().enumerate() {
            match fp {
                GridFootprint::Empty => {}
                GridFootprint::Overflow => {
                    if let Some(ov) = raw_overflow.as_mut() {
                        ov.push(idx as u32);
                    }
                }
                GridFootprint::Cells { x0, y0, x1, y1 } => {
                    for cy in y0..=y1 {
                        let row_off = (cy * cols) as usize;
                        for cx in x0..=x1 {
                            if let Some(cell) = raw_cells[row_off + cx as usize].as_mut() {
                                cell.push(idx as u32);
                            }
                        }
                    }
                }
            }
        }
        Self {
            width,
            height,
            cols,
            rows,
            linear_small: false,
            cells: raw_cells.into_iter().map(|c| c.map(Arc::new)).collect(),
            overflow: raw_overflow.map(Arc::new),
        }
    }

    fn footprint_for(width: f32, height: f32, cols: u32, rows: u32, rect: Rect) -> GridFootprint {
        if !(rect.x.is_finite()
            && rect.y.is_finite()
            && rect.width.is_finite()
            && rect.height.is_finite())
            || rect.width <= 0.0
            || rect.height <= 0.0
            || width <= 0.0
            || height <= 0.0
        {
            return GridFootprint::Empty;
        }
        let clipped = intersect_rect(rect, Rect::new(0.0, 0.0, width, height));
        if clipped.width <= 0.0 || clipped.height <= 0.0 {
            return GridFootprint::Empty;
        }
        let x0 = ((clipped.x / GRID_CELL_SIZE).floor().max(0.0) as u32).min(cols - 1);
        let y0 = ((clipped.y / GRID_CELL_SIZE).floor().max(0.0) as u32).min(rows - 1);
        let x1 = ((clipped.right() / GRID_CELL_SIZE).floor().max(0.0) as u32).min(cols - 1);
        let y1 = ((clipped.bottom() / GRID_CELL_SIZE).floor().max(0.0) as u32).min(rows - 1);
        let span = (x1 - x0 + 1).saturating_mul(y1 - y0 + 1);
        if span > MAX_CELLS_PER_ITEM {
            GridFootprint::Overflow
        } else {
            GridFootprint::Cells { x0, y0, x1, y1 }
        }
    }

    /// 网格建表时的逻辑视口尺寸；供增量混合规划器验证物理视口未越出网格索引边界。
    #[inline]
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn covers_logical(&self, logical_w: f32, logical_h: f32) -> bool {
        self.linear_small || (logical_w <= self.width + 1.0 && logical_h <= self.height + 1.0)
    }

    /// 判定单个条目从 `old_bounds` 变更到 `new_bounds` 是否跨越了空间网格单元边界；
    /// 供增量发射在调用 `Arc::make_mut` 前 O(1) 短路，消除纯原地动画（如旋转图标）的网格整表克隆。
    #[inline]
    pub(crate) fn footprint_differs(&self, old_bounds: Rect, new_bounds: Rect) -> bool {
        if self.linear_small || self.cells.is_empty() {
            return false;
        }
        Self::footprint_for(self.width, self.height, self.cols, self.rows, old_bounds)
            != Self::footprint_for(self.width, self.height, self.cols, self.rows, new_bounds)
    }

    /// 增量更新单个条目的空间足迹：足迹不变时零分配、零修改。
    pub(crate) fn update_item(&mut self, item_idx: u32, old_bounds: Rect, new_bounds: Rect) {
        if self.linear_small || self.cells.is_empty() {
            return;
        }
        let old_fp = Self::footprint_for(self.width, self.height, self.cols, self.rows, old_bounds);
        let new_fp = Self::footprint_for(self.width, self.height, self.cols, self.rows, new_bounds);
        if old_fp == new_fp {
            return;
        }
        match old_fp {
            GridFootprint::Empty => {}
            GridFootprint::Overflow => {
                if let Some(ov) = self.overflow.as_mut() {
                    remove_sorted(Arc::make_mut(ov), item_idx);
                }
            }
            GridFootprint::Cells { x0, y0, x1, y1 } => {
                for cy in y0..=y1 {
                    let row_off = (cy * self.cols) as usize;
                    for cx in x0..=x1 {
                        if let GridFootprint::Cells {
                            x0: nx0,
                            y0: ny0,
                            x1: nx1,
                            y1: ny1,
                        } = new_fp
                            && cx >= nx0
                            && cx <= nx1
                            && cy >= ny0
                            && cy <= ny1
                        {
                            continue;
                        }
                        if let Some(cell) = self.cells[row_off + cx as usize].as_mut() {
                            remove_sorted(Arc::make_mut(cell), item_idx);
                        }
                    }
                }
            }
        }
        match new_fp {
            GridFootprint::Empty => {}
            GridFootprint::Overflow => {
                let ov = self
                    .overflow
                    .get_or_insert_with(|| Arc::new(Vec::with_capacity(4)));
                insert_sorted(Arc::make_mut(ov), item_idx);
            }
            GridFootprint::Cells { x0, y0, x1, y1 } => {
                for cy in y0..=y1 {
                    let row_off = (cy * self.cols) as usize;
                    for cx in x0..=x1 {
                        if let GridFootprint::Cells {
                            x0: ox0,
                            y0: oy0,
                            x1: ox1,
                            y1: oy1,
                        } = old_fp
                            && cx >= ox0
                            && cx <= ox1
                            && cy >= oy0
                            && cy <= oy1
                        {
                            continue;
                        }
                        let cell = self.cells[row_off + cx as usize]
                            .get_or_insert_with(|| Arc::new(Vec::with_capacity(4)));
                        insert_sorted(Arc::make_mut(cell), item_idx);
                    }
                }
            }
        }
    }

    /// 查询与任意逻辑矩形相交的全部候选展示项下标（按绘制顺序升序、去重）。
    pub(crate) fn query_rects(&self, rects: &[Rect], max_item: usize, out: &mut Vec<u32>) {
        out.clear();
        if rects.is_empty() || max_item == 0 {
            return;
        }
        let max_u32 = max_item as u32;
        if self.linear_small {
            let has_valid = rects.iter().any(|&rect| {
                let clipped = intersect_rect(rect, Rect::new(0.0, 0.0, self.width, self.height));
                clipped.width > 0.0 && clipped.height > 0.0
            });
            if has_valid {
                out.extend(0..max_u32);
            }
            return;
        }
        if self.cells.is_empty() {
            return;
        }
        let mut any_valid = false;
        let use_stack_bitset = self.cells.len() <= 512;
        let mut visited_bits = [0_u64; 8];
        let mut visited_heap: Vec<u64> = if use_stack_bitset {
            Vec::new()
        } else {
            vec![0_u64; self.cells.len().div_ceil(64)]
        };
        for &rect in rects {
            let clipped = intersect_rect(rect, Rect::new(0.0, 0.0, self.width, self.height));
            if clipped.width <= 0.0 || clipped.height <= 0.0 {
                continue;
            }
            any_valid = true;
            let x0 = ((clipped.x / GRID_CELL_SIZE).floor().max(0.0) as u32).min(self.cols - 1);
            let y0 = ((clipped.y / GRID_CELL_SIZE).floor().max(0.0) as u32).min(self.rows - 1);
            let x1 =
                ((clipped.right() / GRID_CELL_SIZE).floor().max(0.0) as u32).min(self.cols - 1);
            let y1 =
                ((clipped.bottom() / GRID_CELL_SIZE).floor().max(0.0) as u32).min(self.rows - 1);
            for cy in y0..=y1 {
                let row_off = (cy * self.cols) as usize;
                for cx in x0..=x1 {
                    let cell_idx = row_off + cx as usize;
                    let word = if use_stack_bitset {
                        &mut visited_bits[cell_idx >> 6]
                    } else {
                        &mut visited_heap[cell_idx >> 6]
                    };
                    let mask = 1_u64 << (cell_idx & 63);
                    let already = (*word & mask) != 0;
                    *word |= mask;
                    if !already && let Some(cell) = self.cells[cell_idx].as_deref() {
                        out.extend(cell.iter().copied().filter(|&i| i < max_u32));
                    }
                }
            }
        }
        if any_valid {
            if let Some(ov) = self.overflow.as_deref() {
                out.extend(ov.iter().copied().filter(|&i| i < max_u32));
            }
            out.sort_unstable();
            out.dedup();
        }
    }

    /// 零分配按绘制顺序逆序遍历覆盖 `point` 所在网格单元及 `overflow` 的全部活跃展示项下标。
    pub(crate) fn query_point_rev(
        &self,
        point: crate::layout::geometry::Point,
        max_item: usize,
    ) -> PointItemsRev<'_> {
        let max_u32 = max_item as u32;
        if max_u32 == 0
            || !point.x.is_finite()
            || !point.y.is_finite()
            || point.x < 0.0
            || point.y < 0.0
            || point.x >= self.width
            || point.y >= self.height
        {
            return PointItemsRev::Empty;
        }
        if self.linear_small {
            return PointItemsRev::Linear { next: max_u32 };
        }
        if self.cells.is_empty() {
            return PointItemsRev::Empty;
        }
        let cx = ((point.x / GRID_CELL_SIZE).floor().max(0.0) as u32).min(self.cols - 1);
        let cy = ((point.y / GRID_CELL_SIZE).floor().max(0.0) as u32).min(self.rows - 1);
        let cell_idx = (cy * self.cols + cx) as usize;
        let cell = self.cells[cell_idx].as_deref().map_or(&[][..], |v| {
            let end = v.partition_point(|&i| i < max_u32);
            &v[..end]
        });
        let overflow = self.overflow.as_deref().map_or(&[][..], |v| {
            let end = v.partition_point(|&i| i < max_u32);
            &v[..end]
        });
        PointItemsRev::Merge { cell, overflow }
    }
}

/// 零分配逆序点查询迭代器（将单元格与 overflow 两个互不相交的升序切片归并为严格降序）。
pub(crate) enum PointItemsRev<'a> {
    Empty,
    Linear {
        next: u32,
    },
    Merge {
        cell: &'a [u32],
        overflow: &'a [u32],
    },
}

impl Iterator for PointItemsRev<'_> {
    type Item = u32;

    #[inline]
    fn next(&mut self) -> Option<u32> {
        match self {
            Self::Empty => None,
            Self::Linear { next } => {
                if *next == 0 {
                    None
                } else {
                    *next -= 1;
                    Some(*next)
                }
            }
            Self::Merge { cell, overflow } => match (cell.last(), overflow.last()) {
                (Some(&c), Some(&o)) => {
                    if c > o {
                        *cell = &cell[..cell.len() - 1];
                        Some(c)
                    } else {
                        *overflow = &overflow[..overflow.len() - 1];
                        Some(o)
                    }
                }
                (Some(&c), None) => {
                    *cell = &cell[..cell.len() - 1];
                    Some(c)
                }
                (None, Some(&o)) => {
                    *overflow = &overflow[..overflow.len() - 1];
                    Some(o)
                }
                (None, None) => None,
            },
        }
    }
}

#[inline]
fn insert_sorted(vec: &mut Vec<u32>, value: u32) {
    if let Err(pos) = vec.binary_search(&value) {
        vec.insert(pos, value);
    }
}

#[inline]
fn remove_sorted(vec: &mut Vec<u32>, value: u32) {
    if let Ok(pos) = vec.binary_search(&value) {
        vec.remove(pos);
    }
}
