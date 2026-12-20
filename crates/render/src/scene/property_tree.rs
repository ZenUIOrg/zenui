//! 三棵正交属性树（[`TransformTree`]、[`ClipTree`]、[`EffectTree`]）。
//!
//! 遵循 Paradigm D（Property Trees + EffectSpan-Chunked Display List）：
//! - [`TransformTree`] 携带当前帧 `world`、`inv_world` 与目标帧 `target_world`（ADR-0079）；
//! - [`ClipTree`] 沿 DOM 裁剪祖先独立于绘制顺序维护，同时缓存 `world_aabb`（含 `clip-path`）与
//!   `overflow_world_aabb`（不含 `clip-path`，保持 `sr-only` UIA 非空且 `IsOffscreen = false`）；
//! - [`EffectTree`] 建模绘制组（`opacity < 1`、`clip-path`、`isolation` 及 S05/S09 滤镜/混合/蒙版插槽），
//!   经单遍 O(effects) 自底向上 `finalize()` 派生 `subtree_has_filter`、`subtree_has_blend` 与
//!   `subtree_world_bounds`。

use std::sync::Arc;

use zenui_presentation::NodeId;
use zenui_style::cascade::{BlendModeVal, FilterOp, filter_ops_has_active};

use crate::layout::geometry::{Point, Rect, Viewport, intersects};
use crate::paint::CornerRadii;

use super::clip_path::{ResolvedClipPath, rect_contains, rounded_rect_contains};
use super::intersect_rect;
use super::motion::PaintMatrix;
use super::pseudo::PaintKey;

/// [`TransformTree`] 节点句柄（`0` 恒为场景根恒等变换）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct TransformId(pub(crate) u32);

impl TransformId {
    pub(crate) const ROOT: Self = Self(0);
}

/// [`ClipTree`] 节点句柄（`0` 恒为窗口视口矩形裁剪）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ClipId(pub(crate) u32);

impl ClipId {
    pub(crate) const ROOT: Self = Self(0);
}

/// [`EffectTree`] 节点句柄（`0` 恒为场景根无效果组）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct EffectId(pub(crate) u32);

impl EffectId {
    pub(crate) const ROOT: Self = Self(0);
}

/// 变换树节点。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TransformNode {
    pub(crate) parent: Option<TransformId>,
    pub(crate) owner: Option<NodeId>,
    /// 相对父节点的局部仿射矩阵（滚动平移、CSS 2D 变换或进出场动效）。
    pub(crate) local: PaintMatrix,
    /// 当前帧累计世界仿射矩阵（`parent.world * local`）。
    pub(crate) world: PaintMatrix,
    /// `world` 的预计算逆矩阵；奇异矩阵（`det ≈ 0`）为 `None`。
    pub(crate) inv_world: Option<PaintMatrix>,
    /// 目标帧累计世界仿射矩阵（供焦点显露与 overlay 锚点放置；无动效时与 `world` 相同）。
    pub(crate) target_world: PaintMatrix,
    /// 是否声明了非 `none` CSS/旧变换（层叠上下文与 `position: fixed` 包含块触发器）。
    pub(crate) has_declared_transform: bool,
    /// 是否为滚动容器平移节点。
    pub(crate) is_scroll_node: bool,
    /// 是否为带 `slide-from` 标记的真实元素主变换节点（退出动画仅对该节点叠加滑出平移，不作用于伪元素）。
    pub(crate) is_slide_target: bool,
}

/// 扁平化变换树（按拓扑序追加，父节点下标恒小于子节点）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TransformTree {
    nodes: Vec<TransformNode>,
}

impl TransformTree {
    pub(crate) fn new() -> Self {
        Self {
            nodes: vec![TransformNode {
                parent: None,
                owner: None,
                local: PaintMatrix::IDENTITY,
                world: PaintMatrix::IDENTITY,
                inv_world: Some(PaintMatrix::IDENTITY),
                target_world: PaintMatrix::IDENTITY,
                has_declared_transform: false,
                is_scroll_node: false,
                is_slide_target: false,
            }],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push(
        &mut self,
        parent: TransformId,
        owner: Option<NodeId>,
        local: PaintMatrix,
        target_local: PaintMatrix,
        has_declared_transform: bool,
        is_scroll_node: bool,
        is_slide_target: bool,
    ) -> TransformId {
        let p = &self.nodes[parent.0 as usize];
        let world = p.world.then(local);
        let target_world = p.target_world.then(target_local);
        let inv_world = world.inverse();
        let id = TransformId(self.nodes.len() as u32);
        self.nodes.push(TransformNode {
            parent: Some(parent),
            owner,
            local,
            world,
            inv_world,
            target_world,
            has_declared_transform,
            is_scroll_node,
            is_slide_target,
        });
        id
    }

    pub(crate) fn get(&self, id: TransformId) -> &TransformNode {
        &self.nodes[id.0 as usize]
    }

    /// 计算绑定到 `(transform_id, local_offset)` 的元素完整世界矩阵（`world * translate(local_offset)`）。
    pub(crate) fn world_with_offset(&self, id: TransformId, local_offset: Point) -> PaintMatrix {
        let base = self.nodes[id.0 as usize].world;
        if local_offset.x == 0.0 && local_offset.y == 0.0 {
            base
        } else {
            base.then(PaintMatrix::translate(local_offset.x, local_offset.y))
        }
    }

    /// 计算绑定到 `(transform_id, local_offset)` 的目标帧完整世界矩阵。
    pub(crate) fn target_world_with_offset(
        &self,
        id: TransformId,
        local_offset: Point,
    ) -> PaintMatrix {
        let base = self.nodes[id.0 as usize].target_world;
        if local_offset.x == 0.0 && local_offset.y == 0.0 {
            base
        } else {
            base.then(PaintMatrix::translate(local_offset.x, local_offset.y))
        }
    }

    /// 将场景坐标点逆映射到 `(transform_id, local_offset)` 的本地坐标系；奇异矩阵返回 `None`。
    pub(crate) fn scene_to_local(
        &self,
        id: TransformId,
        local_offset: Point,
        scene_point: Point,
    ) -> Option<Point> {
        let inv = self.nodes[id.0 as usize].inv_world?;
        let p = inv.map_point(scene_point);
        let lx = p.x - local_offset.x;
        let ly = p.y - local_offset.y;
        (lx.is_finite() && ly.is_finite()).then_some(Point::new(lx, ly))
    }

    /// 将本地矩形映射为当前帧场景 AABB。
    pub(crate) fn map_local_rect(&self, id: TransformId, local_offset: Point, rect: Rect) -> Rect {
        let shifted = Rect::new(
            rect.x + local_offset.x,
            rect.y + local_offset.y,
            rect.width,
            rect.height,
        );
        self.nodes[id.0 as usize].world.map_rect(shifted)
    }
}

/// 单个裁剪节点在其所属 `transform_id` + `local_offset` 局部坐标系下的几何形状。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ClipShape {
    /// 轴对齐矩形（在所属局部坐标系下）。
    Rect(Rect),
    /// 带四角独立椭圆圆角的矩形（如 `overflow: hidden; border-radius: ...`）。
    RoundedRect { rect: Rect, radii: CornerRadii },
    /// 预求值的 CSS `clip-path` 几何（含 `Fill` 环绕规则与解析点内快路径）。
    ClipPath(Arc<ResolvedClipPath>),
}

impl ClipShape {
    pub(crate) fn local_bounds(&self) -> Rect {
        match self {
            Self::Rect(r) | Self::RoundedRect { rect: r, .. } => *r,
            Self::ClipPath(cp) => cp.bounds,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Rect(r) | Self::RoundedRect { rect: r, .. } => r.width <= 0.0 || r.height <= 0.0,
            Self::ClipPath(cp) => cp.is_empty,
        }
    }

    pub(crate) fn contains_local(&self, pt: Point) -> bool {
        match self {
            Self::Rect(r) => rect_contains(*r, pt),
            Self::RoundedRect { rect, radii } => rounded_rect_contains(*rect, *radii, pt),
            Self::ClipPath(cp) => cp.contains_local(pt),
        }
    }
}

/// 裁剪树节点。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClipNode {
    pub(crate) parent: Option<ClipId>,
    pub(crate) depth: u16,
    pub(crate) transform_id: TransformId,
    /// 相对 `transform_id` 原点的平移偏移（避免为每个静态 `overflow: hidden` 盒分配 `TransformNode`）。
    pub(crate) local_offset: Point,
    pub(crate) shape: ClipShape,
    /// 是否由 CSS `clip-path` 产生（`true` 时不收窄 `overflow_world_aabb`，确保 `sr-only` UIA 可见）。
    pub(crate) is_clip_path: bool,
    /// 若该 `clip-path` 节点归属于某个 [`EffectId`]，记录其句柄以便编码器避免图层裁剪与 `raw_clips` 重复叠加。
    pub(crate) owner_effect: Option<EffectId>,
    /// 累计世界空间保守包围盒（所有祖先裁剪与本节点裁剪的交集）。
    pub(crate) world_aabb: Rect,
    /// 仅包含祖先与自身 overflow/视口裁剪的世界空间包围盒（排除 `clip-path`，供 UIA 边界与 `IsOffscreen` 使用）。
    pub(crate) overflow_world_aabb: Rect,
    /// 不含视口裁剪的祖先与自身裁剪世界包围盒（`None` 表示仅受视口约束，供离屏滤镜反向可见性判断使用）。
    pub(crate) non_viewport_world_aabb: Option<Rect>,
    /// 排除视口后的裁剪链本身是否已退化为空（如空 `clip-path` 或互不相交的祖先 `overflow`）。
    pub(crate) non_viewport_empty: bool,
    /// 累计裁剪区域是否已退化为空。
    pub(crate) is_empty: bool,
}

/// 扁平化裁剪树（DOM 裁剪层级，完全正交于层叠绘制顺序）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClipTree {
    nodes: Vec<ClipNode>,
}

impl ClipTree {
    pub(crate) fn new(viewport: Viewport) -> Self {
        let vp = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
        let is_empty = vp.width <= 0.0 || vp.height <= 0.0;
        Self {
            nodes: vec![ClipNode {
                parent: None,
                depth: 0,
                transform_id: TransformId::ROOT,
                local_offset: Point::ZERO,
                shape: ClipShape::Rect(vp),
                is_clip_path: false,
                owner_effect: None,
                world_aabb: vp,
                overflow_world_aabb: vp,
                non_viewport_world_aabb: None,
                non_viewport_empty: false,
                is_empty,
            }],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push(
        &mut self,
        transforms: &TransformTree,
        parent: ClipId,
        transform_id: TransformId,
        local_offset: Point,
        shape: ClipShape,
        is_clip_path: bool,
        owner_effect: Option<EffectId>,
    ) -> ClipId {
        let p = &self.nodes[parent.0 as usize];
        let depth = p.depth.saturating_add(1);
        let shape_empty = shape.is_empty();
        let own_world = if shape_empty {
            Rect::new(0.0, 0.0, 0.0, 0.0)
        } else {
            transforms.map_local_rect(transform_id, local_offset, shape.local_bounds())
        };
        let world_aabb = if p.is_empty || shape_empty {
            Rect::new(0.0, 0.0, 0.0, 0.0)
        } else {
            intersect_rect(p.world_aabb, own_world)
        };
        let overflow_world_aabb = if is_clip_path {
            p.overflow_world_aabb
        } else if shape_empty {
            Rect::new(0.0, 0.0, 0.0, 0.0)
        } else {
            intersect_rect(p.overflow_world_aabb, own_world)
        };
        let non_viewport_world_aabb = if p.non_viewport_empty || shape_empty {
            Some(Rect::new(0.0, 0.0, 0.0, 0.0))
        } else {
            Some(match p.non_viewport_world_aabb {
                Some(pa) => intersect_rect(pa, own_world),
                None => own_world,
            })
        };
        let non_viewport_empty = p.non_viewport_empty
            || shape_empty
            || non_viewport_world_aabb.is_some_and(|r| r.width <= 0.0 || r.height <= 0.0);
        let is_empty =
            p.is_empty || shape_empty || world_aabb.width <= 0.0 || world_aabb.height <= 0.0;
        let id = ClipId(self.nodes.len() as u32);
        self.nodes.push(ClipNode {
            parent: Some(parent),
            depth,
            transform_id,
            local_offset,
            shape,
            is_clip_path,
            owner_effect,
            world_aabb,
            overflow_world_aabb,
            non_viewport_world_aabb,
            non_viewport_empty,
            is_empty,
        });
        id
    }

    pub(crate) fn get(&self, id: ClipId) -> &ClipNode {
        &self.nodes[id.0 as usize]
    }

    /// 校验场景坐标点是否同时通过 `clip_id` 及其全部祖先裁剪节点（含旋转/圆角 `overflow` 与 `clip-path`）。
    pub(crate) fn contains_point(
        &self,
        transforms: &TransformTree,
        clip_id: ClipId,
        scene_point: Point,
    ) -> bool {
        let leaf = &self.nodes[clip_id.0 as usize];
        if leaf.is_empty || !rect_contains(leaf.world_aabb, scene_point) {
            return false;
        }
        let mut cursor = Some(clip_id);
        while let Some(id) = cursor {
            let node = &self.nodes[id.0 as usize];
            let Some(local_pt) =
                transforms.scene_to_local(node.transform_id, node.local_offset, scene_point)
            else {
                return false;
            };
            if !node.shape.contains_local(local_pt) {
                return false;
            }
            cursor = node.parent;
        }
        true
    }

    /// 计算两个裁剪节点的最近公共祖先（O(depth)，零堆分配）。
    pub(crate) fn lca(&self, mut a: ClipId, mut b: ClipId) -> ClipId {
        let mut da = self.nodes[a.0 as usize].depth;
        let mut db = self.nodes[b.0 as usize].depth;
        while da > db {
            a = self.nodes[a.0 as usize].parent.unwrap_or(ClipId::ROOT);
            da -= 1;
        }
        while db > da {
            b = self.nodes[b.0 as usize].parent.unwrap_or(ClipId::ROOT);
            db -= 1;
        }
        while a != b {
            a = self.nodes[a.0 as usize].parent.unwrap_or(ClipId::ROOT);
            b = self.nodes[b.0 as usize].parent.unwrap_or(ClipId::ROOT);
        }
        a
    }

    /// 收集从 `ancestor`（不含）向下到 `leaf`（含）的路径节点序列（按由浅入深排列）。
    pub(crate) fn collect_path_below(
        &self,
        ancestor: ClipId,
        mut leaf: ClipId,
        out: &mut Vec<ClipId>,
    ) {
        out.clear();
        while leaf != ancestor {
            out.push(leaf);
            match self.nodes[leaf.0 as usize].parent {
                Some(parent) => leaf = parent,
                None => break,
            }
        }
        out.reverse();
    }
}

/// 效果组的稳定归属身份（供增量 damage 识别条目切换至参数相同但归属不同的效果组）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EffectGroupKey {
    /// 场景根无效果组。
    Root,
    /// 真实元素或 `::before`/`::after` 合成伪元素建立的效果组。
    Element(PaintKey),
    /// 正在退出的 overlay 根包裹组。
    ExitOverlay(NodeId),
}

/// 按 CSS Filter Effects 1 声明顺序计算滤镜链在局部坐标系下的保守四向外扩 `[left, top, right, bottom]`（逻辑 px，恒 ≥ 0）。
pub(crate) fn compute_filter_local_outset(ops: &[FilterOp]) -> [f32; 4] {
    let mut left = 0.0_f32;
    let mut top = 0.0_f32;
    let mut right = 0.0_f32;
    let mut bottom = 0.0_f32;
    for &op in ops {
        match op {
            FilterOp::Blur(px) => {
                let r = 3.0 * px.to_f32_px().max(0.0);
                if r.is_finite() && r > 0.0 {
                    left += r;
                    top += r;
                    right += r;
                    bottom += r;
                }
            }
            FilterOp::DropShadow {
                offset_x,
                offset_y,
                blur_radius,
                color,
            } => {
                if color.alpha() == 0 {
                    continue;
                }
                let dx = offset_x.to_f32_px();
                let dy = offset_y.to_f32_px();
                let r = 3.0 * blur_radius.to_f32_px().max(0.0);
                if dx.is_finite() && dy.is_finite() && r.is_finite() {
                    left += (-dx + r).max(0.0);
                    right += (dx + r).max(0.0);
                    top += (-dy + r).max(0.0);
                    bottom += (dy + r).max(0.0);
                }
            }
            FilterOp::Brightness(_)
            | FilterOp::Contrast(_)
            | FilterOp::Grayscale(_)
            | FilterOp::HueRotate(_)
            | FilterOp::Invert(_)
            | FilterOp::Opacity(_)
            | FilterOp::Saturate(_)
            | FilterOp::Sepia(_) => {}
        }
    }
    [left, top, right, bottom]
}

/// 将局部坐标四向外扩 `[left, top, right, bottom]` 经 2×2 线性世界变换矩阵映射为场景轴对齐四向外扩。
pub(crate) fn map_local_outset_to_world(world: PaintMatrix, outset: [f32; 4]) -> [f32; 4] {
    let [l, t, r, b] = outset;
    if l <= 0.0 && t <= 0.0 && r <= 0.0 && b <= 0.0 {
        return [0.0; 4];
    }
    let [ma, mb, mc, md, _, _] = world.components();
    let wr = ma.max(0.0) * r + (-ma).max(0.0) * l + mc.max(0.0) * b + (-mc).max(0.0) * t;
    let wl = (-ma).max(0.0) * r + ma.max(0.0) * l + (-mc).max(0.0) * b + mc.max(0.0) * t;
    let wb = mb.max(0.0) * r + (-mb).max(0.0) * l + md.max(0.0) * b + (-md).max(0.0) * t;
    let wt = (-mb).max(0.0) * r + mb.max(0.0) * l + (-md).max(0.0) * b + md.max(0.0) * t;
    [wl.max(0.0), wt.max(0.0), wr.max(0.0), wb.max(0.0)]
}

/// 绘制效果组节点（与 CSS 层叠上下文一一对应，保证在展示列表中形成连续非交错区间）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EffectNode {
    pub(crate) parent: Option<EffectId>,
    pub(crate) depth: u16,
    pub(crate) group_key: EffectGroupKey,
    pub(crate) transform_id: TransformId,
    pub(crate) local_offset: Point,
    /// 效果组外部生效的祖先裁剪（不含本节点自身的 `clip_path`）。
    pub(crate) clip_id: ClipId,
    /// 组不透明度（`0.0..=1.0`）。
    pub(crate) opacity: f32,
    /// 组级 `clip-path`（非 `None` 时同时在 `ClipTree` 存在对应裁剪节点）。
    pub(crate) clip_path: Option<Arc<ResolvedClipPath>>,
    /// 组级 `mix-blend-mode`（`Normal` 表示默认 `SrcOver`）。
    pub(crate) mix_blend_mode: BlendModeVal,
    /// 组级类型化 CSS `filter` 操作链（含非恒等操作时由 WGSL Render-Graph 合成）。
    pub(crate) filter_ops: Option<Arc<[FilterOp]>>,
    /// 是否作为 CSS 层叠上下文隔离组（阻止后代 `mix-blend-mode` 穿透本组）。
    pub(crate) isolation: bool,
    /// CSS Filter Effects 2 Backdrop Root 标记（S09 直接复用）。
    pub(crate) is_backdrop_root: bool,
    /// 子树内是否存在滤镜原语（S03 模糊阴影或 S05 非恒等 `filter`），由 `finalize` 派生。
    pub(crate) subtree_has_filter: bool,
    /// 子树内是否存在需要被本组隔离的非 `Normal` 混合模式，由 `finalize` 派生。
    pub(crate) subtree_has_blend: bool,
    /// 组级滤镜局部坐标四向外扩 `[left, top, right, bottom]`（逻辑 px）。
    pub(crate) filter_outset: [f32; 4],
    /// 组级滤镜经世界变换展开后的四向外扩 `[left, top, right, bottom]`（场景 px），由 `finalize` 派生。
    pub(crate) world_filter_outset: [f32; 4],
    /// 整个效果组子树在场景坐标系下的保守包围盒，由 `finalize` 自底向上汇总。
    pub(crate) subtree_world_bounds: Rect,
    /// 本组自身 `clip-path` 是否为空（如 `inset(50%)`）。
    pub(crate) empty_clip: bool,
}

impl EffectNode {
    /// 整个效果组在 GPU 绘制上完全不可见（`opacity <= 0.0` 或空 `clip-path`），可整段短路跳过。
    pub(crate) fn is_invisible(&self) -> bool {
        self.opacity <= 0.0 || self.empty_clip
    }

    /// 该节点是否拥有至少一个非恒等 CSS `filter` 操作（需分配 WGSL Render-Graph 离屏 pass）。
    pub(crate) fn has_active_filter(&self) -> bool {
        self.filter_ops
            .as_deref()
            .is_some_and(filter_ops_has_active)
    }

    /// 是否需要分配 `vello_gpu` 离屏 `Regular` 图层（包裹 `opacity`、`mix-blend-mode`、带滤镜 `clip-path` 或有混合后代的隔离组）。
    ///
    /// - `opacity < 1.0` 或 `mix-blend-mode != normal` 必须建组；
    /// - 纯 `clip-path`（`opacity == 1.0`、`Normal` 混合且子树无滤镜）退化为零纹理 CPU `raw_clip`；
    /// - 层叠上下文隔离组仅在子树存在未隔离混合后代时建组，无混合后代时零 GPU 图层开销。
    pub(crate) fn needs_gpu_layer(&self) -> bool {
        if self.parent.is_none() || self.is_invisible() {
            return false;
        }
        self.opacity < 1.0
            || self.mix_blend_mode != BlendModeVal::Normal
            || (self.clip_path.is_some() && self.subtree_has_filter)
            || (self.isolation && self.subtree_has_blend)
    }

    /// 该节点的 `clip-path` 是否已烘焙进自身的 `Regular` GPU 图层（`ActiveClipStack` 据此免除重复压入 `raw_clips`）。
    pub(crate) fn clip_path_baked_by_layer(&self) -> bool {
        self.clip_path.is_some() && self.needs_gpu_layer()
    }
}

/// 扁平化效果树（按拓扑序追加，父节点下标恒小于子节点）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EffectTree {
    nodes: Vec<EffectNode>,
}

impl EffectTree {
    pub(crate) fn new() -> Self {
        Self {
            nodes: vec![EffectNode {
                parent: None,
                depth: 0,
                group_key: EffectGroupKey::Root,
                transform_id: TransformId::ROOT,
                local_offset: Point::ZERO,
                clip_id: ClipId::ROOT,
                opacity: 1.0,
                clip_path: None,
                mix_blend_mode: BlendModeVal::Normal,
                filter_ops: None,
                isolation: false,
                is_backdrop_root: true,
                subtree_has_filter: false,
                subtree_has_blend: false,
                filter_outset: [0.0; 4],
                world_filter_outset: [0.0; 4],
                subtree_world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
                empty_clip: false,
            }],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push(
        &mut self,
        parent: EffectId,
        group_key: EffectGroupKey,
        transform_id: TransformId,
        local_offset: Point,
        clip_id: ClipId,
        opacity: f32,
        clip_path: Option<Arc<ResolvedClipPath>>,
        mix_blend_mode: BlendModeVal,
        filter_ops: Option<Arc<[FilterOp]>>,
        isolation: bool,
        is_backdrop_root: bool,
    ) -> EffectId {
        let p_depth = self.nodes[parent.0 as usize].depth;
        let opacity = opacity.clamp(0.0, 1.0);
        let empty_clip = clip_path.as_ref().is_some_and(|cp| cp.is_empty);
        let filter_outset = filter_ops
            .as_deref()
            .map_or([0.0; 4], compute_filter_local_outset);
        let id = EffectId(self.nodes.len() as u32);
        self.nodes.push(EffectNode {
            parent: Some(parent),
            depth: p_depth.saturating_add(1),
            group_key,
            transform_id,
            local_offset,
            clip_id,
            opacity,
            clip_path,
            mix_blend_mode,
            filter_ops,
            isolation,
            is_backdrop_root,
            subtree_has_filter: false,
            subtree_has_blend: false,
            filter_outset,
            world_filter_outset: [0.0; 4],
            subtree_world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            empty_clip,
        });
        id
    }

    pub(crate) fn get(&self, id: EffectId) -> &EffectNode {
        &self.nodes[id.0 as usize]
    }

    pub(crate) fn get_mut(&mut self, id: EffectId) -> &mut EffectNode {
        &mut self.nodes[id.0 as usize]
    }

    /// 标记某个效果节点直接包含滤镜绘制项（如模糊 `box-shadow` / `text-shadow`）。
    pub(crate) fn mark_has_filter(&mut self, id: EffectId) {
        self.nodes[id.0 as usize].subtree_has_filter = true;
    }

    /// 并入单个直属条目的世界包围盒。
    pub(crate) fn include_bounds(&mut self, id: EffectId, rect: Rect) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let slot = &mut self.nodes[id.0 as usize].subtree_world_bounds;
        *slot = union_non_empty(*slot, rect);
    }

    /// 单遍 O(effects) 自底向上汇总 `subtree_has_filter`、`subtree_has_blend`、`world_filter_outset` 与 `subtree_world_bounds`。
    ///
    /// - 拓扑序保证父下标严格小于子下标，一次逆序扫描即可完成全部派生；
    /// - 隔离边界（`isolation == true`）吸收后代的未隔离混合模式，仅将本节点自身的非 `Normal`
    ///   `mix_blend_mode` 向上传播，避免祖先层叠上下文分配多余隔离图层。
    pub(crate) fn finalize(&mut self, transforms: &TransformTree) {
        for idx in (1..self.nodes.len()).rev() {
            let parent = self.nodes[idx].parent;
            let has_own_filter = self.nodes[idx].has_active_filter();
            if has_own_filter {
                self.nodes[idx].subtree_has_filter = true;
            }
            let world_outset = if has_own_filter {
                let w = transforms
                    .world_with_offset(self.nodes[idx].transform_id, self.nodes[idx].local_offset);
                map_local_outset_to_world(w, self.nodes[idx].filter_outset)
            } else {
                [0.0; 4]
            };
            self.nodes[idx].world_filter_outset = world_outset;
            if world_outset.iter().any(|&v| v > 0.0) {
                let [wl, wt, wr, wb] = world_outset;
                let b = &mut self.nodes[idx].subtree_world_bounds;
                if b.width > 0.0 && b.height > 0.0 {
                    *b = Rect::new(b.x - wl, b.y - wt, b.width + wl + wr, b.height + wt + wb);
                }
            }
            let has_filter = self.nodes[idx].subtree_has_filter;
            let self_blends = self.nodes[idx].mix_blend_mode != BlendModeVal::Normal;
            let escapes_blend = if self.nodes[idx].isolation {
                self_blends
            } else {
                self.nodes[idx].subtree_has_blend || self_blends
            };
            let bounds = self.nodes[idx].subtree_world_bounds;
            if let Some(pid) = parent {
                let p = &mut self.nodes[pid.0 as usize];
                p.subtree_has_filter |= has_filter;
                p.subtree_has_blend |= escapes_blend;
                if bounds.width > 0.0 && bounds.height > 0.0 {
                    p.subtree_world_bounds = union_non_empty(p.subtree_world_bounds, bounds);
                }
            }
        }
    }

    /// 判断 `id` 或其任一祖先效果节点是否不可见（`opacity <= 0` 或空 `clip-path`）。
    pub(crate) fn is_effectively_invisible(&self, mut id: EffectId) -> bool {
        loop {
            let node = &self.nodes[id.0 as usize];
            if node.is_invisible() {
                return true;
            }
            match node.parent {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// 汇总 `id` 及其全部祖先效果节点在世界坐标系下的累计四向滤镜外扩 `[wl, wt, wr, wb]`
    /// （供 Phase 1 绘制可见性剔除使用，不改变命中或 UIA 边界）。
    pub(crate) fn ancestor_world_filter_outset(
        &self,
        transforms: &TransformTree,
        mut id: EffectId,
    ) -> [f32; 4] {
        let mut total = [0.0_f32; 4];
        while id != EffectId::ROOT {
            let node = &self.nodes[id.0 as usize];
            if node.has_active_filter() {
                let w = transforms.world_with_offset(node.transform_id, node.local_offset);
                let out = map_local_outset_to_world(w, node.filter_outset);
                for i in 0..4 {
                    total[i] += out[i];
                }
            }
            match node.parent {
                Some(p) => id = p,
                None => break,
            }
        }
        total
    }

    /// 结合祖先滤镜外扩与非视口裁剪盒判断 `world_r` 是否可能在视口内产出可见像素（仅用于绘制可见性，不改命中或 UIA）。
    pub(crate) fn rect_paint_visible(
        world_r: Rect,
        clip_node: &ClipNode,
        ancestor_filter_outset: [f32; 4],
        viewport_rect: Rect,
    ) -> bool {
        let has_outset = ancestor_filter_outset.iter().any(|&v| v > 0.0);
        if !has_outset {
            return intersects(world_r, clip_node.world_aabb);
        }
        if clip_node.non_viewport_empty || viewport_rect.width <= 0.0 || viewport_rect.height <= 0.0
        {
            return false;
        }
        let pre = match clip_node.non_viewport_world_aabb {
            Some(nv) => intersect_rect(world_r, nv),
            None => world_r,
        };
        if pre.width <= 0.0 || pre.height <= 0.0 {
            return false;
        }
        let [wl, wt, wr, wb] = ancestor_filter_outset;
        let expanded = Rect::new(
            pre.x - wl,
            pre.y - wt,
            pre.width + wl + wr,
            pre.height + wt + wb,
        );
        intersects(expanded, viewport_rect)
    }
}

/// 一帧场景的三棵正交属性树集合。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PropertyTrees {
    pub(crate) transforms: TransformTree,
    pub(crate) clips: ClipTree,
    pub(crate) effects: EffectTree,
}

impl PropertyTrees {
    pub(crate) fn new(viewport: Viewport) -> Self {
        Self {
            transforms: TransformTree::new(),
            clips: ClipTree::new(viewport),
            effects: EffectTree::new(),
        }
    }
}

pub(crate) fn union_non_empty(a: Rect, b: Rect) -> Rect {
    if a.width <= 0.0 || a.height <= 0.0 {
        return b;
    }
    if b.width <= 0.0 || b.height <= 0.0 {
        return a;
    }
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Rect::new(left, top, right - left, bottom - top)
}

#[cfg(test)]
mod tests {
    use zenui_style::PaintTransform;
    use zenui_style::cascade::{
        ClipBasicShape, ClipGeometryBox, ClipPathVal, FixedPercent, FixedPx, LengthPercentage,
    };

    use super::*;
    use crate::scene::clip_path::resolve_clip_path;

    #[test]
    fn clip_tree_tracks_sr_only_overflow_aabb_separately_from_clip_path() {
        let mut pt = PropertyTrees::new(Viewport::new(800.0, 600.0, 1.0).unwrap());
        let overflow_clip = pt.clips.push(
            &pt.transforms,
            ClipId::ROOT,
            TransformId::ROOT,
            Point::new(10.0, 20.0),
            ClipShape::Rect(Rect::new(0.0, 0.0, 1.0, 1.0)),
            false,
            None,
        );
        let lp50 = LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0));
        let sr_cp = Arc::new(resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Inset {
                    top: lp50,
                    right: lp50,
                    bottom: lp50,
                    left: lp50,
                    round: None,
                }),
            },
            Rect::new(0.0, 0.0, 1.0, 1.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        ));
        let eff = pt.effects.push(
            EffectId::ROOT,
            EffectGroupKey::Root,
            TransformId::ROOT,
            Point::new(10.0, 20.0),
            overflow_clip,
            1.0,
            Some(Arc::clone(&sr_cp)),
            BlendModeVal::Normal,
            None,
            true,
            true,
        );
        let cp_clip = pt.clips.push(
            &pt.transforms,
            overflow_clip,
            TransformId::ROOT,
            Point::new(10.0, 20.0),
            ClipShape::ClipPath(sr_cp),
            true,
            Some(eff),
        );

        let node = pt.clips.get(cp_clip);
        assert!(node.is_empty);
        assert_eq!(node.world_aabb.width, 0.0);
        // `overflow_world_aabb` excludes `clip-path` so UIA keeps `sr-only`'s 1×1 rect!
        assert_eq!(node.overflow_world_aabb, Rect::new(10.0, 20.0, 1.0, 1.0));
        assert!(
            !pt.clips
                .contains_point(&pt.transforms, cp_clip, Point::new(10.5, 20.5))
        );
        assert!(pt.effects.get(eff).is_invisible());
    }

    #[test]
    fn rotated_rounded_clip_and_singular_transform_hit_test() {
        let mut pt = PropertyTrees::new(Viewport::new(400.0, 400.0, 1.0).unwrap());
        let rot =
            PaintMatrix::from_transform(PaintTransform::rotate(45.0), Point::new(100.0, 100.0));
        let t_rot = pt
            .transforms
            .push(TransformId::ROOT, None, rot, rot, true, false, false);
        let clip_rot = pt.clips.push(
            &pt.transforms,
            ClipId::ROOT,
            t_rot,
            Point::new(50.0, 50.0),
            ClipShape::RoundedRect {
                rect: Rect::new(0.0, 0.0, 100.0, 100.0),
                radii: CornerRadii::uniform(20.0, 20.0),
            },
            false,
            None,
        );
        // Center (100, 100) stays inside rotated rounded rect.
        assert!(
            pt.clips
                .contains_point(&pt.transforms, clip_rot, Point::new(100.0, 100.0))
        );
        // Far tip of rotated square at (100, 100 - 50*sqrt(2) + 2) ≈ (100, 31) is shaved off by 20px corner radius!
        assert!(
            !pt.clips
                .contains_point(&pt.transforms, clip_rot, Point::new(100.0, 32.0))
        );

        // Singular `scale(0)` transform returns `None` on inverse map and rejects hit-test.
        let singular =
            PaintMatrix::from_transform(PaintTransform::scale(0.0), Point::new(0.0, 0.0));
        let t_zero = pt.transforms.push(
            TransformId::ROOT,
            None,
            singular,
            singular,
            true,
            false,
            false,
        );
        assert!(pt.transforms.get(t_zero).inv_world.is_none());
        assert!(
            pt.transforms
                .scene_to_local(t_zero, Point::ZERO, Point::new(10.0, 10.0))
                .is_none()
        );
    }

    #[test]
    fn effect_tree_finalize_propagates_filter_and_elides_isolation_without_blend() {
        let mut pt = PropertyTrees::new(Viewport::new(400.0, 400.0, 1.0).unwrap());
        let iso = pt.effects.push(
            EffectId::ROOT,
            EffectGroupKey::Root,
            TransformId::ROOT,
            Point::ZERO,
            ClipId::ROOT,
            1.0,
            None,
            BlendModeVal::Normal,
            None,
            true,
            true,
        );
        let lp10 = LengthPercentage::Px(FixedPx::from_px_i32(10));
        let cp = Arc::new(resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Inset {
                    top: lp10,
                    right: lp10,
                    bottom: lp10,
                    left: lp10,
                    round: None,
                }),
            },
            Rect::new(0.0, 0.0, 100.0, 100.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        ));
        let cp_eff = pt.effects.push(
            iso,
            EffectGroupKey::Root,
            TransformId::ROOT,
            Point::ZERO,
            ClipId::ROOT,
            1.0,
            Some(cp),
            BlendModeVal::Normal,
            None,
            true,
            true,
        );
        pt.effects
            .include_bounds(cp_eff, Rect::new(10.0, 10.0, 80.0, 80.0));
        pt.effects.finalize(&pt.transforms);
        // No filter, no blend -> BOTH `isolation` and pure `clip-path` need 0 GPU layers!
        assert!(!pt.effects.get(iso).needs_gpu_layer());
        assert!(!pt.effects.get(cp_eff).needs_gpu_layer());
        assert_eq!(
            pt.effects.get(iso).subtree_world_bounds,
            Rect::new(10.0, 10.0, 80.0, 80.0)
        );

        // Once a child item marks `has_filter`, `cp_eff` promotes to GPU layer so `raw_clips` stay empty for filters!
        pt.effects.mark_has_filter(cp_eff);
        pt.effects.finalize(&pt.transforms);
        assert!(pt.effects.get(cp_eff).needs_gpu_layer());
        assert!(pt.effects.get(cp_eff).clip_path_baked_by_layer());
        // `isolation` STILL elides its GPU layer because `subtree_has_blend == false`.
        assert!(!pt.effects.get(iso).needs_gpu_layer());
    }
}
