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

use crate::layout::geometry::{Point, Rect, Viewport};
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
        self.push_with_target_parent(
            parent,
            parent,
            owner,
            local,
            target_local,
            has_declared_transform,
            is_scroll_node,
            is_slide_target,
        )
    }

    /// 在当前帧与目标帧的包含块父变换不同（例如祖先 `filter`/`transform` 过渡改变 `fixed` 包含块）
    /// 时分别沿 `parent` 与 `target_parent` 累积 `world` 与 `target_world`。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_with_target_parent(
        &mut self,
        parent: TransformId,
        target_parent: TransformId,
        owner: Option<NodeId>,
        local: PaintMatrix,
        target_local: PaintMatrix,
        has_declared_transform: bool,
        is_scroll_node: bool,
        is_slide_target: bool,
    ) -> TransformId {
        let world = self.nodes[parent.0 as usize].world.then(local);
        let target_world = self.nodes[target_parent.0 as usize]
            .target_world
            .then(target_local);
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
    /// 本裁剪节点自身几何经世界变换后的保守包围盒（不含祖先裁剪，供跨越滤镜边界的分段裁剪求交使用）。
    pub(crate) own_world_aabb: Rect,
    /// 本裁剪节点自身几何是否退化为空。
    pub(crate) shape_empty: bool,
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
                own_world_aabb: vp,
                shape_empty: is_empty,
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
            own_world_aabb: own_world,
            shape_empty,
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

    /// 将 `rect` 依次与 `from_clip`（含）向上至 `stop_clip`（不含）路径上的非视口裁剪节点求交。
    ///
    /// 先取 `lca(from_clip, stop_clip)` 作为停点，避免 `position: fixed` 跳出祖先 `overflow`
    /// 裁剪链时越界；跳过 `ClipId::ROOT` 与归属于 `skip_owner_effect` 的自身 `clip-path`。
    /// 当 `inflate_aa_clips` 为 `true`（供 damage 保守计算使用）时，对圆角、`clip-path` 与非平移变换裁剪按 ±1px 扩边。
    pub(crate) fn intersect_range(
        &self,
        transforms: &TransformTree,
        mut rect: Rect,
        from_clip: ClipId,
        stop_clip: ClipId,
        skip_owner_effect: Option<EffectId>,
        inflate_aa_clips: bool,
    ) -> Rect {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        }
        let stop = self.lca(from_clip, stop_clip);
        let mut cursor = from_clip;
        while cursor != stop && cursor != ClipId::ROOT {
            let node = &self.nodes[cursor.0 as usize];
            if skip_owner_effect.is_none_or(|oe| node.owner_effect != Some(oe)) {
                if node.shape_empty {
                    return Rect::new(0.0, 0.0, 0.0, 0.0);
                }
                let mut clip_box = node.own_world_aabb;
                if inflate_aa_clips && clip_node_has_aa_edge(node, transforms) {
                    clip_box = Rect::new(
                        clip_box.x - 1.0,
                        clip_box.y - 1.0,
                        clip_box.width + 2.0,
                        clip_box.height + 2.0,
                    );
                }
                rect = intersect_rect(rect, clip_box);
                if rect.width <= 0.0 || rect.height <= 0.0 {
                    return Rect::new(0.0, 0.0, 0.0, 0.0);
                }
            }
            match node.parent {
                Some(p) => cursor = p,
                None => break,
            }
        }
        rect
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
    /// 本节点是否直接拥有滤镜绘制项（S03 模糊阴影），供 `finalize` 幂等重算派生位。
    pub(crate) own_has_filter: bool,
    /// 直属绘制条目的世界包围盒并集，供 `finalize` 幂等重算 `subtree_world_bounds`。
    pub(crate) own_world_bounds: Rect,
    /// 子树内是否存在滤镜原语（S03 模糊阴影或 S05 非恒等 `filter`），由 `finalize` 派生。
    pub(crate) subtree_has_filter: bool,
    /// 子树内是否存在需要被本组隔离的非 `Normal` 混合模式，由 `finalize` 派生。
    pub(crate) subtree_has_blend: bool,
    /// 组级滤镜局部坐标四向外扩 `[left, top, right, bottom]`（逻辑 px）。
    pub(crate) filter_outset: [f32; 4],
    /// 组级滤镜经世界变换展开后的四向外扩 `[left, top, right, bottom]`（场景 px）。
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
                own_has_filter: false,
                own_world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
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
        transforms: &TransformTree,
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
        let world_filter_outset = if filter_ops.as_deref().is_some_and(filter_ops_has_active) {
            let w = transforms.world_with_offset(transform_id, local_offset);
            map_local_outset_to_world(w, filter_outset)
        } else {
            [0.0; 4]
        };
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
            own_has_filter: false,
            own_world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            subtree_has_filter: false,
            subtree_has_blend: false,
            filter_outset,
            world_filter_outset,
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
        let node = &mut self.nodes[id.0 as usize];
        node.own_has_filter = true;
        node.subtree_has_filter = true;
    }

    /// 并入单个直属条目的世界包围盒。
    pub(crate) fn include_bounds(&mut self, id: EffectId, rect: Rect) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let node = &mut self.nodes[id.0 as usize];
        node.own_world_bounds = union_non_empty(node.own_world_bounds, rect);
        node.subtree_world_bounds = union_non_empty(node.subtree_world_bounds, rect);
    }

    /// 单遍 O(effects) 自底向上幂等汇总 `subtree_has_filter`、`subtree_has_blend`、`world_filter_outset` 与 `subtree_world_bounds`。
    ///
    /// - 每次调用前先从 `own_*` 原值重置派生字段，确保退出动画二次调用时结果严格幂等；
    /// - 隔离边界（`isolation == true`）吸收后代的未隔离混合模式，仅将本节点自身的非 `Normal`
    ///   `mix_blend_mode` 向上传播，避免祖先层叠上下文分配多余隔离图层。
    pub(crate) fn finalize(&mut self, transforms: &TransformTree) {
        for node in &mut self.nodes {
            let has_own_filter = node.has_active_filter();
            node.subtree_has_filter = node.own_has_filter || has_own_filter;
            node.subtree_has_blend = false;
            node.subtree_world_bounds = node.own_world_bounds;
            node.world_filter_outset = if has_own_filter {
                let w = transforms.world_with_offset(node.transform_id, node.local_offset);
                map_local_outset_to_world(w, node.filter_outset)
            } else {
                [0.0; 4]
            };
        }
        for idx in (1..self.nodes.len()).rev() {
            let parent = self.nodes[idx].parent;
            let world_outset = self.nodes[idx].world_filter_outset;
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

    /// 增量更新既有效果节点的组不透明度（仅用于 Tier 1B 在 `(0, 1)` 开区间内连续更新）。
    pub(crate) fn set_opacity(&mut self, id: EffectId, opacity: f32) {
        self.nodes[id.0 as usize].opacity = opacity.clamp(0.0, 1.0);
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

    /// 判断 `id` 或其任一祖先效果节点是否存在非零世界空间滤镜外扩（供可见性与 damage O(1) 快路径分支使用）。
    pub(crate) fn has_ancestor_filter_outset(&self, mut id: EffectId) -> bool {
        while id != EffectId::ROOT {
            let node = &self.nodes[id.0 as usize];
            if node.world_filter_outset.iter().any(|&v| v > 0.0) {
                return true;
            }
            match node.parent {
                Some(p) => id = p,
                None => break,
            }
        }
        false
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

    /// 严格按 W3C 顺序（`前置裁剪 → 滤镜四向外扩 → 自身 clip-path → 祖先裁剪 → 视口`）
    /// 将 `world_r` 自底向上传播过整条效果链与裁剪链，作为可见性剔除、条目 damage 与光标 damage 的唯一真相源。
    pub(crate) fn propagate_rect_through_effects(
        &self,
        world_r: Rect,
        start_clip_id: ClipId,
        start_effect_id: EffectId,
        apply_viewport_clip: bool,
        inflate_aa_clips: bool,
    ) -> Rect {
        if world_r.width <= 0.0 || world_r.height <= 0.0 {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        }
        if !self.effects.has_ancestor_filter_outset(start_effect_id) {
            if apply_viewport_clip && !inflate_aa_clips {
                let c = self.clips.get(start_clip_id);
                if c.is_empty {
                    return Rect::new(0.0, 0.0, 0.0, 0.0);
                }
                return intersect_rect(world_r, c.world_aabb);
            }
            let r = self.clips.intersect_range(
                &self.transforms,
                world_r,
                start_clip_id,
                ClipId::ROOT,
                None,
                inflate_aa_clips,
            );
            if !apply_viewport_clip || r.width <= 0.0 || r.height <= 0.0 {
                return r;
            }
            let vp = self.clips.get(ClipId::ROOT);
            if vp.shape_empty {
                return Rect::new(0.0, 0.0, 0.0, 0.0);
            }
            return intersect_rect(r, vp.own_world_aabb);
        }

        let mut rect = world_r;
        let mut cur_clip = start_clip_id;
        let mut cur_eid = start_effect_id;
        while cur_eid != EffectId::ROOT {
            let eff = self.effects.get(cur_eid);
            if eff.has_active_filter() {
                // 1. 仅施加本滤镜内部前置裁剪（跳过本组后置 `clip-path` 与全部祖先裁剪）。
                rect = self.clips.intersect_range(
                    &self.transforms,
                    rect,
                    cur_clip,
                    eff.clip_id,
                    Some(cur_eid),
                    inflate_aa_clips,
                );
                if rect.width <= 0.0 || rect.height <= 0.0 {
                    return Rect::new(0.0, 0.0, 0.0, 0.0);
                }
                // 2. 沿本滤镜世界外扩展开。
                let [wl, wt, wr, wb] = eff.world_filter_outset;
                if wl > 0.0 || wt > 0.0 || wr > 0.0 || wb > 0.0 {
                    rect = Rect::new(
                        rect.x - wl,
                        rect.y - wt,
                        rect.width + wl + wr,
                        rect.height + wt + wb,
                    );
                }
                // 3. 施加本滤镜的后置 `clip-path`。
                if let Some(cp) = &eff.clip_path {
                    if cp.is_empty {
                        return Rect::new(0.0, 0.0, 0.0, 0.0);
                    }
                    let mut cp_world = self
                        .transforms
                        .world_with_offset(eff.transform_id, eff.local_offset)
                        .map_rect(cp.bounds);
                    if inflate_aa_clips && cp_world.width > 0.0 && cp_world.height > 0.0 {
                        cp_world = Rect::new(
                            cp_world.x - 1.0,
                            cp_world.y - 1.0,
                            cp_world.width + 2.0,
                            cp_world.height + 2.0,
                        );
                    }
                    rect = intersect_rect(rect, cp_world);
                    if rect.width <= 0.0 || rect.height <= 0.0 {
                        return Rect::new(0.0, 0.0, 0.0, 0.0);
                    }
                }
                cur_clip = eff.clip_id;
            }
            match eff.parent {
                Some(p) => cur_eid = p,
                None => break,
            }
        }
        // 4. 施加最外层滤镜之上的全部非视口祖先裁剪，最后按需与视口求交。
        rect = self.clips.intersect_range(
            &self.transforms,
            rect,
            cur_clip,
            ClipId::ROOT,
            None,
            inflate_aa_clips,
        );
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        }
        if apply_viewport_clip {
            let vp = self.clips.get(ClipId::ROOT);
            if vp.shape_empty {
                return Rect::new(0.0, 0.0, 0.0, 0.0);
            }
            rect = intersect_rect(rect, vp.own_world_aabb);
        }
        rect
    }

    /// 结合 W3C 滤镜外扩与分阶段裁剪顺序判断 `world_r` 是否可能在视口内产出可见绘制像素（不改变命中或 UIA）。
    pub(crate) fn rect_paint_visible(
        &self,
        world_r: Rect,
        start_clip_id: ClipId,
        start_effect_id: EffectId,
    ) -> bool {
        let out = self.propagate_rect_through_effects(
            world_r,
            start_clip_id,
            start_effect_id,
            true,
            false,
        );
        out.width > 0.0 && out.height > 0.0
    }
}

fn clip_node_has_aa_edge(node: &ClipNode, transforms: &TransformTree) -> bool {
    matches!(node.shape, ClipShape::RoundedRect { radii, .. } if !radii.is_zero())
        || matches!(node.shape, ClipShape::ClipPath(_))
        || transforms.get(node.transform_id).world.world_aa_margin() > 0.0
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
            &pt.transforms,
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
            &pt.transforms,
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
            &pt.transforms,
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

    #[test]
    fn effect_tree_finalize_is_idempotent_for_active_filters() {
        let mut pt = PropertyTrees::new(Viewport::new(400.0, 400.0, 1.0).unwrap());
        let ops: Arc<[FilterOp]> = Arc::from([FilterOp::DropShadow {
            offset_x: FixedPx::from_px_i32(40),
            offset_y: FixedPx::from_px_i32(0),
            blur_radius: FixedPx::from_px_i32(0),
            color: zenui_style::cascade::ColorRgba::new(0, 255, 0, 255),
        }]);
        let f = pt.effects.push(
            &pt.transforms,
            EffectId::ROOT,
            EffectGroupKey::Root,
            TransformId::ROOT,
            Point::ZERO,
            ClipId::ROOT,
            1.0,
            None,
            BlendModeVal::Normal,
            Some(ops),
            true,
            true,
        );
        pt.effects
            .include_bounds(f, Rect::new(10.0, 10.0, 20.0, 20.0));
        pt.effects.finalize(&pt.transforms);
        let first = pt.effects.get(f).subtree_world_bounds;
        assert_eq!(first, Rect::new(10.0, 10.0, 60.0, 20.0));
        pt.effects.finalize(&pt.transforms);
        assert_eq!(
            pt.effects.get(f).subtree_world_bounds,
            first,
            "second finalize call must not double-expand world_filter_outset"
        );
    }

    #[test]
    fn propagate_rect_through_effects_respects_pre_vs_post_filter_clip_order() {
        let mut pt = PropertyTrees::new(Viewport::new(200.0, 200.0, 1.0).unwrap());
        let ancestor_ovf = pt.clips.push(
            &pt.transforms,
            ClipId::ROOT,
            TransformId::ROOT,
            Point::ZERO,
            ClipShape::Rect(Rect::new(50.0, 50.0, 100.0, 100.0)),
            false,
            None,
        );
        let ops: Arc<[FilterOp]> = Arc::from([FilterOp::DropShadow {
            offset_x: FixedPx::from_px_i32(40),
            offset_y: FixedPx::from_px_i32(0),
            blur_radius: FixedPx::from_px_i32(0),
            color: zenui_style::cascade::ColorRgba::new(0, 255, 0, 255),
        }]);
        let lp0 = LengthPercentage::Px(FixedPx::from_px_i32(0));
        let lp50 = LengthPercentage::Px(FixedPx::from_px_i32(50));
        let cp = Arc::new(resolve_clip_path(
            &ClipPathVal {
                reference_box: ClipGeometryBox::BorderBox,
                shape: Some(ClipBasicShape::Inset {
                    top: lp0,
                    right: lp0,
                    bottom: lp0,
                    left: lp50,
                    round: None,
                }),
            },
            Rect::new(0.0, 0.0, 150.0, 150.0),
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            CornerRadii::ZERO,
        ));
        let f_eff = pt.effects.push(
            &pt.transforms,
            EffectId::ROOT,
            EffectGroupKey::Root,
            TransformId::ROOT,
            Point::ZERO,
            ancestor_ovf,
            1.0,
            Some(Arc::clone(&cp)),
            BlendModeVal::Normal,
            Some(ops),
            true,
            true,
        );
        let self_clip = pt.clips.push(
            &pt.transforms,
            ancestor_ovf,
            TransformId::ROOT,
            Point::ZERO,
            ClipShape::ClipPath(cp),
            true,
            Some(f_eff),
        );
        // Own pre-filter overflow `[10..40]` is strictly disjoint from ancestor_ovf `[50..150]`!
        let own_ovf = pt.clips.push(
            &pt.transforms,
            self_clip,
            TransformId::ROOT,
            Point::ZERO,
            ClipShape::Rect(Rect::new(10.0, 60.0, 30.0, 30.0)),
            false,
            None,
        );
        // Child inside `[20..40]` casts +40px drop-shadow to `[60..80]` inside both clip-path and ancestor_ovf!
        let propagated = pt.propagate_rect_through_effects(
            Rect::new(20.0, 70.0, 20.0, 20.0),
            own_ovf,
            f_eff,
            true,
            false,
        );
        assert_eq!(propagated, Rect::new(50.0, 70.0, 30.0, 20.0));
        assert!(pt.rect_paint_visible(Rect::new(20.0, 70.0, 20.0, 20.0), own_ovf, f_eff));
        // Child clipped away by pre-filter `own_ovf` `[10..40]` stays culled even though +40px would reach `[50..150]`.
        assert!(!pt.rect_paint_visible(Rect::new(0.0, 70.0, 5.0, 20.0), own_ovf, f_eff));
    }
}
