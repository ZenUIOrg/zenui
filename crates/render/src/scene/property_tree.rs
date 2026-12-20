//! 三棵正交属性树（[`TransformTree`]、[`ClipTree`]、[`EffectTree`]）。
//!
//! 遵循 Paradigm D（Property Trees + EffectSpan-Chunked Display List）：
//! - [`TransformTree`] 携带当前帧 `world`、`inv_world` 与目标帧 `target_world`（ADR-0079）；
//! - [`ClipTree`] 沿 DOM 裁剪祖先独立于绘制顺序维护，同时缓存 `world_aabb`（含 `clip-path`）与
//!   `overflow_world_aabb`（不含 `clip-path`，保持 `sr-only` UIA 非空且 `IsOffscreen = false`）；
//! - [`EffectTree`] 建模绘制组（`opacity < 1`、`clip-path`、`isolation` 及 S05/S09 滤镜/混合/蒙版插槽），
//!   经单遍 O(effects) 自底向上 `finalize()` 派生 `subtree_has_filter`、`subtree_has_blend` 与
//!   `subtree_world_bounds`。

#![allow(dead_code)]

use std::sync::Arc;

use zenui_presentation::NodeId;

use crate::layout::geometry::{Point, Rect, Viewport};
use crate::paint::CornerRadii;

use super::clip_path::{ResolvedClipPath, rect_contains, rounded_rect_contains};
use super::intersect_rect;
use super::motion::PaintMatrix;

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
        });
        id
    }

    pub(crate) fn get(&self, id: TransformId) -> &TransformNode {
        &self.nodes[id.0 as usize]
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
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

    /// 将本地坐标点前向映射到场景坐标系。
    pub(crate) fn local_to_scene(
        &self,
        id: TransformId,
        local_offset: Point,
        local_point: Point,
    ) -> Point {
        let shifted = Point::new(
            local_point.x + local_offset.x,
            local_point.y + local_offset.y,
        );
        self.nodes[id.0 as usize].world.map_point(shifted)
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

    /// 将本地矩形映射为目标帧场景 AABB。
    pub(crate) fn map_target_local_rect(
        &self,
        id: TransformId,
        local_offset: Point,
        rect: Rect,
    ) -> Rect {
        let shifted = Rect::new(
            rect.x + local_offset.x,
            rect.y + local_offset.y,
            rect.width,
            rect.height,
        );
        self.nodes[id.0 as usize].target_world.map_rect(shifted)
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
            is_empty,
        });
        id
    }

    pub(crate) fn get(&self, id: ClipId) -> &ClipNode {
        &self.nodes[id.0 as usize]
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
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

/// 绘制效果组节点（与 CSS 层叠上下文一一对应，保证在展示列表中形成连续非交错区间）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EffectNode {
    pub(crate) parent: Option<EffectId>,
    pub(crate) depth: u16,
    pub(crate) owner: Option<NodeId>,
    pub(crate) transform_id: TransformId,
    pub(crate) local_offset: Point,
    /// 效果组外部生效的祖先裁剪（不含本节点自身的 `clip_path`）。
    pub(crate) clip_id: ClipId,
    /// 组不透明度（`0.0..=1.0`）。
    pub(crate) opacity: f32,
    /// 组级 `clip-path`（非 `None` 时同时在 `ClipTree` 存在对应裁剪节点）。
    pub(crate) clip_path: Option<Arc<ResolvedClipPath>>,
    /// CSS `isolation: isolate`。
    pub(crate) isolation: bool,
    /// CSS Filter Effects 2 Backdrop Root 标记（S09 直接复用）。
    pub(crate) is_backdrop_root: bool,
    /// 子树内是否存在滤镜原语（S03 模糊阴影或 S05 `filter`），由 `finalize` 派生。
    pub(crate) subtree_has_filter: bool,
    /// 子树内是否存在非 `Normal` 混合模式（S05 启用后按此省去无混合后代的 `isolation` 图层）。
    pub(crate) subtree_has_blend: bool,
    /// 组级滤镜外扩像素（S04 恒为 `0.0`，S05 填充模糊/阴影外扩）。
    pub(crate) filter_outset_px: f32,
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

    /// 是否需要分配 `vello_gpu` 离屏 `Regular` 图层。
    ///
    /// - `opacity < 1.0` 必须建组（防止重叠子节点互相透出，ADR-0077）；
    /// - 纯 `clip-path`（`opacity == 1.0` 且子树无滤镜/混合）退化为零纹理 CPU `raw_clip`；
    /// - 纯 `isolation: isolate` 在子树无混合模式时零 GPU 图层开销。
    pub(crate) fn needs_gpu_layer(&self) -> bool {
        if self.parent.is_none() || self.is_invisible() {
            return false;
        }
        self.opacity < 1.0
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
                owner: None,
                transform_id: TransformId::ROOT,
                local_offset: Point::ZERO,
                clip_id: ClipId::ROOT,
                opacity: 1.0,
                clip_path: None,
                isolation: false,
                is_backdrop_root: true,
                subtree_has_filter: false,
                subtree_has_blend: false,
                filter_outset_px: 0.0,
                subtree_world_bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
                empty_clip: false,
            }],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push(
        &mut self,
        parent: EffectId,
        owner: Option<NodeId>,
        transform_id: TransformId,
        local_offset: Point,
        clip_id: ClipId,
        opacity: f32,
        clip_path: Option<Arc<ResolvedClipPath>>,
        isolation: bool,
    ) -> EffectId {
        let p_depth = self.nodes[parent.0 as usize].depth;
        let opacity = opacity.clamp(0.0, 1.0);
        let empty_clip = clip_path.as_ref().is_some_and(|cp| cp.is_empty);
        let is_backdrop_root = opacity < 1.0 || clip_path.is_some() || isolation;
        let id = EffectId(self.nodes.len() as u32);
        self.nodes.push(EffectNode {
            parent: Some(parent),
            depth: p_depth.saturating_add(1),
            owner,
            transform_id,
            local_offset,
            clip_id,
            opacity,
            clip_path,
            isolation,
            is_backdrop_root,
            subtree_has_filter: false,
            subtree_has_blend: false,
            filter_outset_px: 0.0,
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

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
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

    /// 单遍 O(effects) 自底向上汇总 `subtree_has_filter`、`subtree_has_blend` 与 `subtree_world_bounds`。
    ///
    /// 利用拓扑序（父下标严格小于子下标）逆序扫描即可完成全部派生。
    pub(crate) fn finalize(&mut self) {
        for idx in (1..self.nodes.len()).rev() {
            let parent = self.nodes[idx].parent;
            let outset = self.nodes[idx].filter_outset_px;
            if outset > 0.0 {
                let b = &mut self.nodes[idx].subtree_world_bounds;
                if b.width > 0.0 && b.height > 0.0 {
                    *b = Rect::new(
                        b.x - outset,
                        b.y - outset,
                        b.width + 2.0 * outset,
                        b.height + 2.0 * outset,
                    );
                }
            }
            let has_filter = self.nodes[idx].subtree_has_filter;
            let has_blend = self.nodes[idx].subtree_has_blend;
            let bounds = self.nodes[idx].subtree_world_bounds;
            if let Some(pid) = parent {
                let p = &mut self.nodes[pid.0 as usize];
                p.subtree_has_filter |= has_filter;
                p.subtree_has_blend |= has_blend;
                if bounds.width > 0.0 && bounds.height > 0.0 {
                    p.subtree_world_bounds = union_non_empty(p.subtree_world_bounds, bounds);
                }
            }
        }
    }

    /// 累计该效果节点及其全部祖先的最终不透明度（用于判断逻辑上是否处于 `opacity == 0` 不可见子树）。
    pub(crate) fn effective_opacity(&self, mut id: EffectId) -> f32 {
        let mut acc = 1.0_f32;
        loop {
            let node = &self.nodes[id.0 as usize];
            acc *= node.opacity;
            match node.parent {
                Some(p) => id = p,
                None => return acc,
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
            None,
            TransformId::ROOT,
            Point::new(10.0, 20.0),
            overflow_clip,
            1.0,
            Some(Arc::clone(&sr_cp)),
            false,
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
            .push(TransformId::ROOT, None, rot, rot, true, false);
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
        let t_zero = pt
            .transforms
            .push(TransformId::ROOT, None, singular, singular, true, false);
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
            None,
            TransformId::ROOT,
            Point::ZERO,
            ClipId::ROOT,
            1.0,
            None,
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
            None,
            TransformId::ROOT,
            Point::ZERO,
            ClipId::ROOT,
            1.0,
            Some(cp),
            false,
        );
        pt.effects
            .include_bounds(cp_eff, Rect::new(10.0, 10.0, 80.0, 80.0));
        pt.effects.finalize();
        // No filter, no blend -> BOTH `isolation` and pure `clip-path` need 0 GPU layers!
        assert!(!pt.effects.get(iso).needs_gpu_layer());
        assert!(!pt.effects.get(cp_eff).needs_gpu_layer());
        assert_eq!(
            pt.effects.get(iso).subtree_world_bounds,
            Rect::new(10.0, 10.0, 80.0, 80.0)
        );

        // Once a child item marks `has_filter`, `cp_eff` promotes to GPU layer so `raw_clips` stay empty for filters!
        pt.effects.mark_has_filter(cp_eff);
        pt.effects.finalize();
        assert!(pt.effects.get(cp_eff).needs_gpu_layer());
        assert!(pt.effects.get(cp_eff).clip_path_baked_by_layer());
        // `isolation` STILL elides its GPU layer because `subtree_has_blend == false`.
        assert!(!pt.effects.get(iso).needs_gpu_layer());
    }
}
