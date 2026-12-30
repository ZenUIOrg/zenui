//! 共享解析圆角裁剪链（`ClipChain`）：逐角支配裁剪与只读 GPU 存储缓冲（`#![forbid(unsafe_code)]`）。
//!
//! 将祖先轴对齐椭圆圆角与凸超椭圆（`K >= 0`、`p ∈ [1, 8]`）`overflow: hidden` 裁剪从
//! `R8Unorm` 掩码 / Tier-1 `SparseStrips` 回退中解放出来：
//! 1. CPU 端按图元物理边界与四角半径在 `f64` 精度下执行两步严格充要/保真裁剪：
//!    - 剔除与图元不相交或严格包含图元对应角的祖先角；
//!    - 对多级嵌套祖先裁剪执行两两逐角支配裁剪（若 `C_a ⊆ C_b` 于角 `k`，则抹去被支配角 `C_b[k]`）；
//! 2. 经剪枝后留存的 `1..=MAX_ACTIVE_CLIP_CHAIN_LEN` 个真实活跃裁剪节点写入每帧只读存储缓冲
//!    `@group(0) @binding(2) clip_chain_nodes`，由全部 Tier-0 管线在片元内联精确求交（零双倍变暗接缝）。

use zenui_gpu::{BufferDescriptor, BufferId, BufferUsages, RenderDevice};
use zenui_style::cascade::CornerShapeVal;

use crate::paint::CornerRadii;
use crate::paint::superellipse::tier0_corner_exponent;
use crate::scene::{ClipId, ClipShape, ClipTree, TransformTree};

use super::PlatformDevice;

/// 单个图元经逐角支配裁剪后允许进入 Tier-0 GPU 解析求交的最大祖先圆角裁剪节点数；
/// 超出时自动回退至 Tier-1 `R8Unorm` `ClipMaskPool`，避免片元内循环预算失控。
pub(super) const MAX_ACTIVE_CLIP_CHAIN_LEN: usize = 8;

/// 单个 GPU `ClipChainNode` 字节大小（4 × `vec4<f32>` = 64 B）。
pub(super) const CLIP_CHAIN_NODE_STRIDE: u64 = 64;

/// 单个物理像素空间轴对齐凸圆角/椭圆/超椭圆裁剪节点（64 B，与 `sdf_common.wgsl` 精确对齐）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClipChainNode {
    /// 裁剪盒物理像素边界 `[x0, y0, x1, y1]`。
    pub(super) rect: [f32; 4],
    /// 四角水平物理半径 `[tl, tr, br, bl]`（被剪枝或直角为 `0.0`）。
    pub(super) radii_x: [f32; 4],
    /// 四角垂直物理半径 `[tl, tr, br, bl]`（被剪枝或直角为 `0.0`）。
    pub(super) radii_y: [f32; 4],
    /// 四角凸超椭圆幂次 `[tl, tr, br, bl]`（`p ∈ [1.0, 8.0]`；直角或被剪枝为 `0.0`）。
    pub(super) corner_p: [f32; 4],
}

impl ClipChainNode {
    /// 若四个角均无活跃曲率（全为直角或已被剪枝），返回 `true`。
    #[inline]
    pub(super) fn has_any_active_corner(&self) -> bool {
        (0..4).any(|k| self.radii_x[k] > 1e-6 && self.radii_y[k] > 1e-6 && self.corner_p[k] > 0.0)
    }

    /// 按偏移 `(dx, dy)` 平移裁剪盒（用于纯 SDF 隔离不透明度组平移至离屏槽位坐标系）。
    #[inline]
    pub(super) fn shift(&mut self, dx: f32, dy: f32) {
        self.rect[0] += dx;
        self.rect[1] += dy;
        self.rect[2] += dx;
        self.rect[3] += dy;
    }

    /// 将单节点按小端字节序打包为 64 B（4 × `vec4<f32>`）。
    #[inline]
    pub(super) fn pack_into(&self, out: &mut Vec<u8>) {
        for v in [self.rect, self.radii_x, self.radii_y, self.corner_p] {
            for f in v {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
    }
}

/// 指向每帧 `clip_chain_nodes` 存储缓冲的切片句柄（`count == 0` 表示零圆角裁剪开销）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct ClipChainRef {
    pub(super) start: u32,
    pub(super) count: u32,
}

impl ClipChainRef {
    pub(super) const EMPTY: Self = Self { start: 0, count: 0 };

    #[cfg(test)]
    #[inline]
    pub(super) const fn is_empty(self) -> bool {
        self.count == 0
    }
}

/// 跨帧复用的 `ClipChainNode` 暂存池（零逐元素堆分配；支持不透明度组隔离与回滚截断）。
#[derive(Default)]
pub(super) struct ClipChainArena {
    pub(super) nodes: Vec<ClipChainNode>,
}

impl ClipChainArena {
    pub(super) fn clear(&mut self) {
        self.nodes.clear();
    }

    pub(super) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(super) fn truncate(&mut self, len: usize) {
        self.nodes.truncate(len);
    }

    /// 在 `dedup_floor..` 作用域内对相同裁剪链去重追加，返回稳定 [`ClipChainRef`]。
    ///
    /// 进入 `PureSdfOpacityGroup` 时将 `dedup_floor` 设为当前 `len()`，确保离屏不透明度组
    /// 与主场景之间绝不共享裁剪节点，平移 `(dx, dy)` 严格隔离无串扰。
    pub(super) fn push_slice(
        &mut self,
        slice: &[ClipChainNode],
        dedup_floor: usize,
    ) -> ClipChainRef {
        if slice.is_empty() {
            return ClipChainRef::EMPTY;
        }
        let n = slice.len();
        // 快速尾部去重：连续同容器子项大概率命中紧邻前一条裁剪链，O(n) 零哈希开销。
        if self.nodes.len() >= dedup_floor + n {
            let tail_start = self.nodes.len() - n;
            if &self.nodes[tail_start..] == slice {
                return ClipChainRef {
                    start: tail_start as u32,
                    count: n as u32,
                };
            }
        }
        let start = self.nodes.len() as u32;
        self.nodes.extend_from_slice(slice);
        ClipChainRef {
            start,
            count: n as u32,
        }
    }

    /// 将当前帧全部裁剪节点打包至连续字节缓冲（空表写入 1 个 64 B 哑零节点满足只读存储缓冲最小尺寸）。
    pub(super) fn pack_bytes(&self, out: &mut Vec<u8>) {
        out.clear();
        if self.nodes.is_empty() {
            out.resize(CLIP_CHAIN_NODE_STRIDE as usize, 0);
            return;
        }
        out.reserve(self.nodes.len() * (CLIP_CHAIN_NODE_STRIDE as usize));
        for node in &self.nodes {
            node.pack_into(out);
        }
    }
}

/// 将 [`CornerRadii`] 与正向轴对齐物理缩放 `(sx, sy)` 降级为 Tier-0 椭圆半径与凸超椭圆幂次。
///
/// 含凹角（`K < 0`）、`p > 8` 或 `r > 4096` 非 `{1, 2, 4}` 一般幂次时返回 `None`，交由 Tier-1 `SparseStrips` 处理。
pub(super) fn tier0_phys_radii_and_p(
    corners: CornerRadii,
    sx: f32,
    sy: f32,
) -> Option<([f32; 4], [f32; 4], [f32; 4])> {
    if !(sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0) {
        return None;
    }
    let raw = [
        (corners.tl, corners.shapes.top_left),
        (corners.tr, corners.shapes.top_right),
        (corners.br, corners.shapes.bottom_right),
        (corners.bl, corners.shapes.bottom_left),
    ];
    let mut rx = [0.0_f32; 4];
    let mut ry = [0.0_f32; 4];
    let mut cp = [0.0_f32; 4];
    for (i, ((lx, ly), shape)) in raw.into_iter().enumerate() {
        let px = ((lx as f32) * sx).max(0.0);
        let py = ((ly as f32) * sy).max(0.0);
        let p = tier0_corner_exponent(px, py, shape)?;
        if p > 0.0 {
            rx[i] = px;
            ry[i] = py;
            cp[i] = p;
        }
    }
    Some((rx, ry, cp))
}

/// 将本地坐标系下的 [`CornerRadii`] 直接降级为 Tier-0 局部椭圆半径与凸超椭圆幂次（供 `sdf_quad_affine` 使用）。
pub(super) fn tier0_local_radii_and_p(
    corners: CornerRadii,
    max_axis_scale: f32,
) -> Option<([f32; 4], [f32; 4], [f32; 4])> {
    if !max_axis_scale.is_finite() || max_axis_scale <= 0.0 {
        return None;
    }
    let raw = [
        (corners.tl, corners.shapes.top_left),
        (corners.tr, corners.shapes.top_right),
        (corners.br, corners.shapes.bottom_right),
        (corners.bl, corners.shapes.bottom_left),
    ];
    let mut rx = [0.0_f32; 4];
    let mut ry = [0.0_f32; 4];
    let mut cp = [0.0_f32; 4];
    for (i, ((lx, ly), shape)) in raw.into_iter().enumerate() {
        let px = (lx as f32).max(0.0);
        let py = (ly as f32).max(0.0);
        // 物理半径阈值按谱范数上界保守校验；非 `bevel (p == 1)` 的曲线角统一限制物理半径 `<= 4096`，
        // 杜绝极端放大+大半径下 `sdf_quad_affine` 中 `un^p + vn^p - 1` 浮点相消。
        let phys_x = px * max_axis_scale;
        let phys_y = py * max_axis_scale;
        let p = tier0_corner_exponent(phys_x, phys_y, shape)?;
        if p > 0.0 {
            if (p - 1.0).abs() >= 1e-4 && phys_x.max(phys_y) > 4096.0 {
                return None;
            }
            rx[i] = px;
            ry[i] = py;
            cp[i] = p;
        }
    }
    Some((rx, ry, cp))
}

/// 将 [`CornerRadii`] 降级为四角严格正圆 `round` 物理半径（供阴影与虚线边框等圆形特化管线使用）。
pub(super) fn circular_phys_radii(corners: CornerRadii, sx: f32, sy: f32) -> Option<[f32; 4]> {
    let check = |(rx, ry): (f64, f64), sh: CornerShapeVal| -> Option<f32> {
        let px = ((rx as f32) * sx).max(0.0);
        let py = ((ry as f32) * sy).max(0.0);
        if px <= 1e-6 && py <= 1e-6 {
            return Some(0.0);
        }
        if sh == CornerShapeVal::SQUARE {
            return Some(0.0);
        }
        if sh == CornerShapeVal::ROUND && (px - py).abs() <= 1e-3 {
            Some(px)
        } else {
            None
        }
    };
    Some([
        check(corners.tl, corners.shapes.top_left)?,
        check(corners.tr, corners.shapes.top_right)?,
        check(corners.br, corners.shapes.bottom_right)?,
        check(corners.bl, corners.shapes.bottom_left)?,
    ])
}

/// 核验 `clip_id` 祖先链是否仅含轴对齐矩形与 Tier-0 椭圆/凸超椭圆圆角裁剪（非 `clip-path`），
/// 并将全部非零裁剪节点收集进 `clips_out` 供逐图元支配剪枝与 GPU 共享 `ClipChain` 求交。
pub(super) fn collect_ancestor_clips(
    clips: &ClipTree,
    transforms: &TransformTree,
    clip_id: ClipId,
    scale: f32,
    cache: &mut [u8],
    clips_out: &mut Vec<ClipChainNode>,
) -> bool {
    if clip_id == ClipId::ROOT {
        return true;
    }
    let idx = clip_id.0 as usize;
    if let Some(&cached) = cache.get(idx) {
        if cached == 2 {
            return true;
        }
        if cached == 1 {
            return false;
        }
    }
    let node = clips.get(clip_id);
    if node.is_clip_path {
        if let Some(slot) = cache.get_mut(idx) {
            *slot = 1;
        }
        return false;
    }
    let [a, b, c, d, tx, ty] = transforms
        .world_with_offset(node.transform_id, node.local_offset)
        .components();
    let axis_ok = a.is_finite()
        && b.is_finite()
        && c.is_finite()
        && d.is_finite()
        && tx.is_finite()
        && ty.is_finite()
        && b.abs() < 1e-5
        && c.abs() < 1e-5
        && a > 1e-5
        && d > 1e-5;
    if !axis_ok {
        if let Some(slot) = cache.get_mut(idx) {
            *slot = 1;
        }
        return false;
    }

    let mut own_has_rounded = false;
    match &node.shape {
        ClipShape::Rect(_) => {}
        ClipShape::RoundedRect { rect, radii } => {
            if !radii.is_zero() {
                let csx = a * scale;
                let csy = d * scale;
                let ctx = tx * scale;
                let cty = ty * scale;
                let Some((rx, ry, cp)) = tier0_phys_radii_and_p(*radii, csx, csy) else {
                    if let Some(slot) = cache.get_mut(idx) {
                        *slot = 1;
                    }
                    return false;
                };
                let cnode = ClipChainNode {
                    rect: [
                        rect.x * csx + ctx,
                        rect.y * csy + cty,
                        rect.right() * csx + ctx,
                        rect.bottom() * csy + cty,
                    ],
                    radii_x: rx,
                    radii_y: ry,
                    corner_p: cp,
                };
                if cnode.has_any_active_corner() {
                    clips_out.push(cnode);
                    own_has_rounded = true;
                }
            }
        }
        ClipShape::ClipPath(_) => {
            if let Some(slot) = cache.get_mut(idx) {
                *slot = 1;
            }
            return false;
        }
    }

    let len_before = clips_out.len();
    let parent_ok = node
        .parent
        .is_none_or(|p| collect_ancestor_clips(clips, transforms, p, scale, cache, clips_out));
    if !parent_ok {
        if let Some(slot) = cache.get_mut(idx) {
            *slot = 1;
        }
        return false;
    }
    let any_rounded = own_has_rounded || clips_out.len() > len_before;
    if let Some(slot) = cache.get_mut(idx) {
        *slot = if any_rounded { 3 } else { 2 };
    }
    true
}

/// 严格数学充分判定：在角 `k`（`0=TL, 1=TR, 2=BR, 3=BL`）处，`inner` 角区域是否完全被 `outer` 角包含（`inner ⊆ outer`）。
///
/// 全程使用 `f64` 并仅在可数学证明集合包含时返回 `true`（零误剪枝）：
/// 1. 若 `inner` 盒不落在 `outer` 盒角象限内（或完全位于 `outer` 角的非曲边直边内侧），立即返回 `true`；
/// 2. 若 `inner` 角为直角，检查其外角顶点是否满足 `outer` 凸超椭圆不等式（严格充要）；
/// 3. 若双方均为标准圆角（`p == 2, rx == ry`），执行精确圆心距判定；
/// 4. 一般椭圆/凸超椭圆：当 `inner` 切点落在 `outer` 切点内侧（`dx + in_rx >= ox && dy + in_ry >= oy`）
///    且 `inner` 曲率不弱于 `outer`（`ip <= op`）时，线性插值单调性严格证明 `u_o^op + v_o^op <= u_i^ip + v_i^ip <= 1`。
#[allow(clippy::too_many_arguments)]
pub(super) fn corner_strictly_contains(
    outer_rect: [f32; 4],
    outer_rx: f32,
    outer_ry: f32,
    outer_p: f32,
    inner_rect: [f32; 4],
    inner_rx: f32,
    inner_ry: f32,
    inner_p: f32,
    corner: usize,
) -> bool {
    if outer_rx <= 1e-6 || outer_ry <= 1e-6 || outer_p <= 0.0 {
        return true;
    }
    if !(outer_rect.iter().all(|v| v.is_finite())
        && inner_rect.iter().all(|v| v.is_finite())
        && outer_rx.is_finite()
        && outer_ry.is_finite()
        && outer_p.is_finite()
        && inner_rx.is_finite()
        && inner_ry.is_finite()
        && inner_p.is_finite())
    {
        return false;
    }
    const EPS: f64 = 1e-4;
    let ox = f64::from(outer_rx);
    let oy = f64::from(outer_ry);
    let op = f64::from(outer_p);
    let in_rx = f64::from(inner_rx);
    let in_ry = f64::from(inner_ry);
    let ip = f64::from(inner_p);

    // `dx` / `dy` 为 `inner` 相对 `outer` 当前角两条外边的内缩距离（允许 `1e-4 px` 浮点容差）。
    let (dx, dy) = match corner {
        0 => (
            f64::from(inner_rect[0]) - f64::from(outer_rect[0]),
            f64::from(inner_rect[1]) - f64::from(outer_rect[1]),
        ),
        1 => (
            f64::from(outer_rect[2]) - f64::from(inner_rect[2]),
            f64::from(inner_rect[1]) - f64::from(outer_rect[1]),
        ),
        2 => (
            f64::from(outer_rect[2]) - f64::from(inner_rect[2]),
            f64::from(outer_rect[3]) - f64::from(inner_rect[3]),
        ),
        _ => (
            f64::from(inner_rect[0]) - f64::from(outer_rect[0]),
            f64::from(outer_rect[3]) - f64::from(inner_rect[3]),
        ),
    };

    // 1. `inner` 完全不进入 `outer` 当前角的 `[ox × oy]` 象限（直边区天然无角裁剪）。
    if dx >= ox - EPS || dy >= oy - EPS {
        return true;
    }
    // `inner` 越出 `outer` 外边，必然存在裁切。
    if dx < -EPS || dy < -EPS {
        return false;
    }
    let dx_c = dx.max(0.0);
    let dy_c = dy.max(0.0);

    // 2. 检查 `inner` 直角外顶点 `(dx, dy)` 是否已落入 `outer` 凸超椭圆内部（对直角图元充要，对圆角图元充分）。
    let ux0 = ((ox - dx_c) / ox).clamp(0.0, 1.0);
    let vy0 = ((oy - dy_c) / oy).clamp(0.0, 1.0);
    let f_vertex = ux0.powf(op) + vy0.powf(op);
    if f_vertex <= 1.0 + 1e-6 {
        return true;
    }

    if in_rx <= 1e-6 || in_ry <= 1e-6 || ip <= 0.0 {
        return false;
    }

    // 3. 标准圆形精确判定（覆盖 `rx == ry, p == 2` 的任意同心/偏心包含）。
    if (op - 2.0).abs() < 1e-4
        && (ip - 2.0).abs() < 1e-4
        && (ox - oy).abs() <= 1e-3
        && (in_rx - in_ry).abs() <= 1e-3
    {
        if in_rx >= ox - EPS {
            return true;
        }
        let diff = ox - in_rx;
        let qx = (diff - dx_c).max(0.0);
        let qy = (diff - dy_c).max(0.0);
        return qx * qx + qy * qy <= diff * diff + 1e-6;
    }

    // 4. 一般椭圆/凸超椭圆充分判定：`dx + in_rx >= ox && dy + in_ry >= oy && ip <= op`。
    if dx_c + in_rx >= ox - EPS && dy_c + in_ry >= oy - EPS && ip <= op + 1e-4 {
        return true;
    }

    false
}

/// 针对单个图元对祖先圆角裁剪列表执行两步逐角支配剪枝，并写入 `arena`（返回 `None` 表示活跃节点数超过上限，回退 Tier-1）。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_pruned_clip_chain(
    ancestor_clips: &[ClipChainNode],
    prim_bounds: [f32; 4],
    prim_rx: [f32; 4],
    prim_ry: [f32; 4],
    prim_p: [f32; 4],
    dedup_floor: usize,
    arena: &mut ClipChainArena,
) -> Option<ClipChainRef> {
    if ancestor_clips.is_empty()
        || prim_bounds[2] <= prim_bounds[0]
        || prim_bounds[3] <= prim_bounds[1]
    {
        return Some(ClipChainRef::EMPTY);
    }

    // 栈上暂存剪枝工作区（绝不堆分配）。
    let mut work = [ClipChainNode {
        rect: [0.0; 4],
        radii_x: [0.0; 4],
        radii_y: [0.0; 4],
        corner_p: [0.0; 4],
    }; 16];
    let mut work_len = 0usize;

    // 1. 逐角过滤已被图元自身严格满足（或图元未触及角盒）的祖先角。
    for &clip in ancestor_clips {
        let mut node = clip;
        for k in 0..4 {
            if node.radii_x[k] <= 1e-6 || node.radii_y[k] <= 1e-6 || node.corner_p[k] <= 0.0 {
                node.radii_x[k] = 0.0;
                node.radii_y[k] = 0.0;
                node.corner_p[k] = 0.0;
                continue;
            }
            if corner_strictly_contains(
                node.rect,
                node.radii_x[k],
                node.radii_y[k],
                node.corner_p[k],
                prim_bounds,
                prim_rx[k],
                prim_ry[k],
                prim_p[k],
                k,
            ) {
                node.radii_x[k] = 0.0;
                node.radii_y[k] = 0.0;
                node.corner_p[k] = 0.0;
            }
        }
        if node.has_any_active_corner() {
            if work_len == work.len() {
                return None;
            }
            work[work_len] = node;
            work_len += 1;
        }
    }

    if work_len == 0 {
        return Some(ClipChainRef::EMPTY);
    }

    // 2. 两两逐角支配裁剪：若祖先 `a` 在角 `k` 处严格位于祖先 `b` 内侧（`a ⊆ b`），则抹除冗余的 `b[k]`。
    for i in 0..work_len {
        for j in 0..work_len {
            if i == j {
                continue;
            }
            for k in 0..4 {
                if work[j].radii_x[k] <= 1e-6
                    || work[j].radii_y[k] <= 1e-6
                    || work[j].corner_p[k] <= 0.0
                {
                    continue;
                }
                if work[i].radii_x[k] <= 1e-6
                    || work[i].radii_y[k] <= 1e-6
                    || work[i].corner_p[k] <= 0.0
                {
                    continue;
                }
                if corner_strictly_contains(
                    work[j].rect,
                    work[j].radii_x[k],
                    work[j].radii_y[k],
                    work[j].corner_p[k],
                    work[i].rect,
                    work[i].radii_x[k],
                    work[i].radii_y[k],
                    work[i].corner_p[k],
                    k,
                ) {
                    work[j].radii_x[k] = 0.0;
                    work[j].radii_y[k] = 0.0;
                    work[j].corner_p[k] = 0.0;
                }
            }
        }
    }

    // 3. 紧缩保留剩余活跃节点并检查上限。
    let mut out_len = 0usize;
    for i in 0..work_len {
        if work[i].has_any_active_corner() {
            work[out_len] = work[i];
            out_len += 1;
        }
    }
    if out_len > MAX_ACTIVE_CLIP_CHAIN_LEN {
        return None;
    }
    Some(arena.push_slice(&work[..out_len], dedup_floor))
}

/// 常驻 64 B 全零只读存储缓冲，供未启用 `ClipChain` 的通道（如 `NativeVectorEngine` / 单元测试）零开销绑定至 `@group(0) @binding(2)`。
pub(super) struct DummyClipChainBuffer {
    device: PlatformDevice,
    buffer: BufferId,
}

impl Drop for DummyClipChainBuffer {
    fn drop(&mut self) {
        self.device.destroy_buffer(self.buffer);
    }
}

impl DummyClipChainBuffer {
    pub(super) fn new(device: &PlatformDevice) -> Self {
        let buffer = device
            .create_buffer(&BufferDescriptor {
                label: Some("zenui dummy clip chain storage"),
                size: CLIP_CHAIN_NODE_STRIDE,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            })
            .expect("dummy clip chain storage");
        device
            .write_buffer(buffer, 0, &[0_u8; CLIP_CHAIN_NODE_STRIDE as usize])
            .expect("dummy clip chain init");
        Self {
            device: device.clone(),
            buffer,
        }
    }

    #[inline]
    pub(super) const fn buffer(&self) -> BufferId {
        self.buffer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_corner_dominance_pruning_eliminates_redundant_and_dominated_ancestors() {
        let outer = ClipChainNode {
            rect: [0.0, 0.0, 200.0, 200.0],
            radii_x: [12.0; 4],
            radii_y: [12.0; 4],
            corner_p: [2.0; 4],
        };
        let inner = ClipChainNode {
            rect: [0.0, 0.0, 200.0, 200.0],
            radii_x: [24.0, 8.0, 24.0, 8.0],
            radii_y: [24.0, 8.0, 24.0, 8.0],
            corner_p: [2.0; 4],
        };
        let mut arena = ClipChainArena::default();
        // Child fills whole [0, 0, 200, 200] with sharp corners:
        // At TL/BR, `inner` (r=24) dominates `outer` (r=12);
        // At TR/BL, `outer` (r=12) dominates `inner` (r=8).
        let r = build_pruned_clip_chain(
            &[outer, inner],
            [0.0, 0.0, 200.0, 200.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            0,
            &mut arena,
        )
        .expect("pruned");
        assert_eq!(r.count, 2);
        let n0 = arena.nodes[r.start as usize];
        let n1 = arena.nodes[r.start as usize + 1];
        assert_eq!(n0.radii_x, [0.0, 12.0, 0.0, 12.0]);
        assert_eq!(n1.radii_x, [24.0, 0.0, 24.0, 0.0]);

        // Identical concentric rounded child (`r=24`) inside `inner` (`r=24`) gets pruned to EMPTY!
        let mut arena2 = ClipChainArena::default();
        let r2 = build_pruned_clip_chain(
            &[outer],
            [0.0, 0.0, 200.0, 200.0],
            [12.0; 4],
            [12.0; 4],
            [2.0; 4],
            0,
            &mut arena2,
        )
        .expect("pruned identical");
        assert!(r2.is_empty());

        // Center-only sharp child far from corners gets pruned to EMPTY!
        let r3 = build_pruned_clip_chain(
            &[outer, inner],
            [40.0, 40.0, 160.0, 160.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            0,
            &mut arena2,
        )
        .expect("pruned interior");
        assert!(r3.is_empty());
    }
}
