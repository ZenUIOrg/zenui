//! overlay 单元的独立测量、锚点解析与延迟发射。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use taffy::NodeId as TaffyNodeId;
use taffy::Size as TaffySize;
use taffy::prelude::AvailableSpace;
use taffy::style::{ExpandedLengthPercentageAuto, LengthPercentageAuto};
use zenui_presentation::{NodeId, PresentationSnapshot, SnapshotElement, SnapshotNode};
use zenui_style::Cursor;
use zenui_style::cascade::CustomPropId;
use zenui_style::vocabulary::CollisionPolicy;

use crate::SceneError;
use crate::layout::geometry::{Point, Rect};
use crate::layout::{layout_error, measure_leaf};
use crate::text::TextShaper;

use super::build::is_overlay_element;
use super::interaction::{InteractionPaths, SceneEnv};
use super::layout::{Emitter, intersect_rect};
use super::motion::{Motion, PaintMatrix};
use super::overlay::{
    AnchorGeometry, OverlayFrame, OverlaySpec, ResolvedPlacement, anchor_visible, arrow_center,
    place,
};
use super::property_tree::{ClipId, EffectId, PropertyTrees, TransformId};
use super::retained::{RetainedLayout, SnapshotIndex, count_nodes};
use super::scroll::{ScrollOffset, band_viewport};
use super::stacking::{
    CollectedTree, LiftedRoot, PendingOverlay, SceneLayer, Stacking, assemble_display_list,
};
use super::style::SizeContext;
use super::style_interp::taffy_direction;
use super::{DisplayList, LayoutStats, Scene, SceneKey, SceneRowBand, next_scene_id};
use crate::layout::geometry::Viewport;

/// 目标帧发射时节点所挂接的父变换帧（`TransformId` + 父坐标系内偏移）。
#[derive(Clone, Copy)]
pub(super) struct TargetParentFrame {
    pub(super) tid: TransformId,
    pub(super) offset: Point,
}

/// 存活期 `<overlay>` 最终测量传递的宽高上限。
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct OverlayMeasureCaps {
    pub(super) width: Option<f32>,
    pub(super) height: Option<f32>,
}

/// 退出幽灵在首个可见帧锁存的原点补偿（普通流/浮层与 `position: fixed` 逐轴静态补偿严格隔离，
/// 避免 `@keyframes`/`allow-discrete` 在退出中途切换 `auto` 或 `position` 时产生跨轴或跨模式串扰）。
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(feature = "motion"), allow(dead_code))]
pub(super) struct GhostAnchorShift {
    pub(super) flow: Option<Point>,
    pub(super) fixed_static_x: Option<f32>,
    pub(super) fixed_static_y: Option<f32>,
}

/// 存活期 `<overlay>` 根的框架、解析放置与最终测量上限快照，供退出幽灵复现存活态几何与变换原点。
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "motion"), allow(dead_code))]
pub(super) struct OverlayGhostState {
    pub(super) is_window_frame: bool,
    pub(super) placement: ResolvedPlacement,
    pub(super) measure_caps: OverlayMeasureCaps,
}

/// 一次 overlay 测量放置的结果。
struct PlacedOverlay {
    rect: Rect,
    placement: ResolvedPlacement,
    measure_caps: OverlayMeasureCaps,
    nodes: u64,
}

impl TargetParentFrame {
    pub(super) const fn new(tid: TransformId, offset: Point) -> Self {
        Self { tid, offset }
    }
}

/// 非 overlay 退场幽灵根在 `fixed_cb`/视口坐标系中的静态定位补偿（当前帧与 L2 目标帧独立）。
#[derive(Clone, Copy, Debug)]
pub(super) struct GhostFixedStaticShift {
    pub(super) root_node: TaffyNodeId,
    pub(super) current: Point,
    pub(super) target: Point,
}

impl Emitter<'_> {
    /// 节点是否为以视口（合成根或独立测量 overlay 根）为包含块的 `position: fixed` 元素。
    pub(super) fn is_viewport_fixed(&self, node: TaffyNodeId) -> bool {
        self.bases
            .get(&node)
            .is_some_and(|base| self.viewport_icb_roots.contains(base))
            && self
                .layout
                .meta
                .get(&node)
                .and_then(|meta| meta.style.as_ref())
                .is_some_and(|s| s.position == taffy::prelude::Position::Fixed)
    }

    /// 节点在目标态下是否为以视口为包含块的 `position: fixed` 元素。
    fn is_target_viewport_fixed(&self, node: TaffyNodeId) -> bool {
        let base = self
            .layout
            .target_bases
            .get(&node)
            .copied()
            .or_else(|| self.layout.tree.parent(node));
        base.is_some_and(|b| self.target_viewport_icb_roots.contains(&b))
            && self
                .layout
                .meta
                .get(&node)
                .and_then(|meta| meta.target_style.as_ref().or(meta.style.as_ref()))
                .is_some_and(|s| s.position == taffy::prelude::Position::Fixed)
    }

    /// 判断布局样式在 X/Y 轴是否均为 `auto`（采用静态定位而非显式 inset）。
    fn fixed_static_axes(style: &taffy::Style) -> (bool, bool) {
        let static_x = matches!(
            style.inset.left.expand(),
            ExpandedLengthPercentageAuto::Auto
        ) && matches!(
            style.inset.right.expand(),
            ExpandedLengthPercentageAuto::Auto
        );
        let static_y = matches!(style.inset.top.expand(), ExpandedLengthPercentageAuto::Auto)
            && matches!(
                style.inset.bottom.expand(),
                ExpandedLengthPercentageAuto::Auto
            );
        (static_x, static_y)
    }

    /// 返回 `viewport_icb_roots` 下 `position: fixed` 节点的基准局部偏移（含静态轴链补偿）。
    ///
    /// 非 overlay 退场幽灵在微场景合成根 `(0, 0)` 处排布后再对齐到 live `fixed_cb`/视口帧；
    /// 提升至合成根的 `position: fixed` 根或后代（含 `::before`/`::after` 伪元素），只要某轴的
    /// 静态定位链直达幽灵根且未被中间显式 inset 的 `position: fixed` 祖先截断，就须补回该轴偏移。
    pub(super) fn fixed_icb_offset_for(&self, child: TaffyNodeId, use_target: bool) -> Point {
        let Some(ghost_shift) = self.ghost_fixed_static_shift else {
            return self.fixed_icb_offset;
        };
        let shift = if use_target {
            ghost_shift.target
        } else {
            ghost_shift.current
        };
        if shift.x == 0.0 && shift.y == 0.0 {
            return self.fixed_icb_offset;
        }
        let style_of = |node: TaffyNodeId| -> Option<&taffy::Style> {
            let meta = self.layout.meta.get(&node)?;
            if use_target {
                meta.target_style.as_ref().or(meta.style.as_ref())
            } else {
                meta.style.as_ref()
            }
        };
        let Some(child_style) = style_of(child) else {
            return self.fixed_icb_offset;
        };
        let (mut static_x, mut static_y) = Self::fixed_static_axes(child_style);
        if !static_x && !static_y {
            return self.fixed_icb_offset;
        }
        if child != ghost_shift.root_node {
            let mut cur = self.layout.tree.parent(child);
            while let Some(ancestor) = cur {
                // `ghost_shift.root_node` 自身的显式轴已在构造 `ghost_shift` 时归零，非 `fixed` 根不截断静态链。
                if ancestor == self.layout.root || ancestor == ghost_shift.root_node {
                    break;
                }
                if let Some(ancestor_style) = style_of(ancestor)
                    && ancestor_style.position == taffy::prelude::Position::Fixed
                {
                    let (ancestor_sx, ancestor_sy) = Self::fixed_static_axes(ancestor_style);
                    static_x &= ancestor_sx;
                    static_y &= ancestor_sy;
                    if !static_x && !static_y {
                        return self.fixed_icb_offset;
                    }
                }
                cur = self.layout.tree.parent(ancestor);
            }
        }
        Point::new(
            self.fixed_icb_offset.x + if static_x { shift.x } else { 0.0 },
            self.fixed_icb_offset.y + if static_y { shift.y } else { 0.0 },
        )
    }

    /// 解析 `child` 在目标布局中的包含块父变换帧；若所在子树未启用 L2 缓存则沿用当前帧父变换。
    pub(super) fn resolve_target_parent_frame(
        &self,
        child: TaffyNodeId,
        dom_parent_tid: TransformId,
        dom_parent_offset: Point,
        cur_child_tid: TransformId,
        cur_child_offset: Point,
    ) -> TargetParentFrame {
        if !self.layout.target_layout_rects.contains_key(&child) {
            return TargetParentFrame::new(cur_child_tid, cur_child_offset);
        }
        if self.is_target_viewport_fixed(child) {
            return TargetParentFrame::new(
                self.fixed_icb_tid,
                self.fixed_icb_offset_for(child, true),
            );
        }
        if let Some(&t_base) = self.layout.target_bases.get(&child)
            && let Some(frame) = self.cb_frames.get(&t_base).copied()
        {
            return TargetParentFrame::new(frame.tid, frame.offset);
        }
        TargetParentFrame::new(dom_parent_tid, dom_parent_offset)
    }

    /// 发射一个 overlay 单元；嵌套单元在父单元之后递归发射。
    pub(super) fn emit_unit(
        &mut self,
        unit: LiftedRoot,
        pending: &HashMap<NodeId, PendingOverlay>,
        shaper: &mut TextShaper,
        scene: &mut Scene,
        collected: &mut CollectedTree,
        overlay_nodes: &mut u64,
    ) -> Result<(), SceneError> {
        if unit.intrinsic {
            let element =
                self.elements
                    .get(&unit.id)
                    .copied()
                    .ok_or_else(|| SceneError::Layout {
                        message: String::from("an overlay root lost its snapshot element"),
                    })?;
            let spec = OverlaySpec::from_element(element)?;
            let anchor = self.resolve_anchor(&spec, scene)?;
            let target_overlay_rect =
                self.ensure_overlay_target_layout(unit.node, &spec, anchor, shaper)?;
            if !self.layout.node_target_establishes_fixed_cb(unit.node) {
                self.target_viewport_icb_roots.insert(unit.node);
            }
            let mut placed = self.place_overlay(unit.node, &spec, anchor, shaper)?;
            self.apply_overlay_feedback_and_conditions(
                element,
                unit.node,
                &spec,
                anchor,
                &mut placed,
                shaper,
            )?;
            let rect = placed.rect;
            let placement = placed.placement;
            let measure_caps = placed.measure_caps;
            *overlay_nodes += placed.nodes;
            if !self.layout.tree.establishes_fixed_cb(unit.node) {
                self.viewport_icb_roots.insert(unit.node);
            }
            self.refresh_bases_subtree(unit.node)?;
            self.refresh_scroll_plan(unit.node, shaper);
            let location = self
                .layout
                .tree
                .layout(unit.node)
                .map_err(layout_error)?
                .location;
            let origin = Point::new(rect.x - location.x, rect.y - location.y);
            let target_origin = target_overlay_rect.map_or(origin, |t_rect| {
                let t_loc =
                    self.layout
                        .target_layout_rects
                        .get(&unit.node)
                        .map_or(location, |tb| taffy::Point {
                            x: tb.rect.x,
                            y: tb.rect.y,
                        });
                Point::new(t_rect.x - t_loc.x, t_rect.y - t_loc.y)
            });
            let scroll = scene.scroll_offset as f32;
            let content_origin = Point::new(origin.x + scroll, origin.y + scroll);
            let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
            let clip = intersect_rect(viewport, rect);
            let local_origin = placement.transform_origin();
            let scene_origin = Point::new(rect.x + local_origin.x, rect.y + local_origin.y);
            let enter = self.motion.enter(
                unit.id,
                scene_origin,
                spec.slide || spec.frame == OverlayFrame::Window,
            );
            let (enter_tid, enter_opacity) = match enter {
                Some(enter) => {
                    let tid = if enter.matrix.is_identity() {
                        TransformId::ROOT
                    } else {
                        Arc::make_mut(&mut scene.property_trees).transforms.push(
                            TransformId::ROOT,
                            Some(unit.id),
                            enter.matrix,
                            PaintMatrix::IDENTITY,
                            false,
                            false,
                            false,
                        )
                    };
                    (tid, enter.opacity)
                }
                None => (TransformId::ROOT, 1.0),
            };
            if let Some(root_idx) = self.emit_node(
                unit.node,
                origin,
                content_origin,
                None,
                clip,
                enter_tid,
                origin,
                TargetParentFrame::new(enter_tid, target_origin),
                ClipId::ROOT,
                ClipId::ROOT,
                EffectId::ROOT,
                false,
                true,
                false,
                Cursor::Default,
                false,
                enter_opacity,
                Some(local_origin),
                &[],
                shaper,
                scene,
                collected,
                SceneLayer::Overlay,
            )? {
                if spec.frame == OverlayFrame::Window
                    && let Some(pe) = collected.nodes[root_idx as usize].paint_element.as_mut()
                {
                    Arc::make_mut(pe).window_frame_overlay = true;
                }
                collected.overlay_roots.push(root_idx);
            }
            if let Some(element) = Arc::make_mut(&mut scene.elements)
                .iter_mut()
                .find(|element| element.id() == unit.id)
            {
                element.set_placement(OverlayGhostState {
                    is_window_frame: spec.frame == OverlayFrame::Window,
                    placement,
                    measure_caps,
                });
            }
        } else {
            let deferred = pending.get(&unit.id).ok_or_else(|| SceneError::Layout {
                message: String::from("a promoted overlay root was not deferred by page emission"),
            })?;
            let saved_clip_paths = std::mem::replace(
                &mut self.active_clip_paths,
                deferred.active_clip_paths.clone(),
            );
            let emitted = self.emit_node(
                deferred.node,
                deferred.origin,
                deferred.content_origin,
                deferred.parent,
                deferred.clip,
                deferred.transform_id,
                deferred.local_offset,
                deferred.target_parent,
                deferred.clip_id,
                deferred.clip_for_fixed,
                EffectId::ROOT,
                false,
                true,
                false,
                Cursor::Default,
                false,
                1.0,
                None,
                &[],
                shaper,
                scene,
                collected,
                SceneLayer::Overlay,
            );
            self.active_clip_paths = saved_clip_paths;
            if let Some(root_idx) = emitted? {
                collected.overlay_roots.push(root_idx);
            }
        }
        for child in unit.children {
            self.emit_unit(child, pending, shaper, scene, collected, overlay_nodes)?;
        }
        Ok(())
    }

    /// 放置后按当前 Taffy 几何补算 overlay 子树内的滚动容器。
    fn refresh_scroll_plan(&mut self, root: TaffyNodeId, shaper: &mut TextShaper) {
        let Emitter {
            layout,
            plan,
            env,
            bases,
            ..
        } = self;
        super::scroll::plan_subtree(layout, root, env, bases, shaper, &mut plan.containers);
    }

    /// 浮层首次放置后，将解析后的 `data-side`、`data-align` 与自定义属性
    /// （`--anchor-width`、`--anchor-height`、`--available-width`、`--available-height`、
    /// `--transform-origin`、`--arrow-offset`）回填到级联树，按需重解析并锁边重排，
    /// 随后执行浮层子树内的 `@container` 容器查询与固定点校验。
    fn apply_overlay_feedback_and_conditions(
        &mut self,
        overlay_element: &SnapshotElement,
        root: TaffyNodeId,
        spec: &OverlaySpec,
        anchor: Option<AnchorGeometry>,
        placed: &mut PlacedOverlay,
        shaper: &mut TextShaper,
    ) -> Result<(), SceneError> {
        if self.layout.cascade.is_active() {
            let cascade_env = self
                .layout
                .cascade_env_for(self.snapshot, self.viewport, self.env);
            let feedback_props = overlay_feedback_props(placed.placement, placed.rect);
            let mut dirty = BTreeSet::new();
            let changed = self.layout.cascade.apply_overlay_placement_feedback(
                overlay_element.key(),
                placed.placement.side().name(),
                placed.placement.align().name(),
                feedback_props,
                &cascade_env,
                &mut dirty,
            );
            if changed {
                let index = SnapshotIndex::new(self.snapshot);
                let mut invalidated = HashSet::new();
                refresh_overlay_subtree_top_down(
                    self.layout,
                    self.snapshot,
                    overlay_element,
                    true,
                    self.viewport,
                    self.env,
                    self.paths,
                    self.motion,
                    &index,
                    &cascade_env,
                    &mut invalidated,
                )?;
                if !invalidated.is_empty() {
                    let was_flipped = placed.placement.flipped();
                    let locked_spec = OverlaySpec {
                        node: spec.node,
                        side: placed.placement.side(),
                        align: spec.align,
                        offset: spec.offset,
                        align_offset: spec.align_offset,
                        collision: if spec.collision == CollisionPolicy::Flip
                            && !placed.placement.inside()
                        {
                            CollisionPolicy::Clamp
                        } else {
                            spec.collision
                        },
                        collision_padding: spec.collision_padding,
                        arrow_padding: spec.arrow_padding,
                        anchor: spec.anchor,
                        point: spec.point,
                        frame: spec.frame,
                        slide: spec.slide,
                    };
                    let mut repl = self.place_overlay(root, &locked_spec, anchor, shaper)?;
                    repl.placement = repl.placement.with_flipped(was_flipped);
                    *placed = repl;
                    // 若二次锁边重排改变了浮层尺寸，同步更新 `--transform-origin`/`--arrow-offset` 等纯值，
                    // 并在子树布局样式发生变化时重新执行 Taffy 布局，防止箭头或子项停留在旧位置。
                    let updated_props = overlay_feedback_props(placed.placement, placed.rect);
                    let mut ignored = BTreeSet::new();
                    if self.layout.cascade.apply_overlay_placement_feedback(
                        overlay_element.key(),
                        placed.placement.side().name(),
                        placed.placement.align().name(),
                        updated_props,
                        &cascade_env,
                        &mut ignored,
                    ) {
                        let mut pass2_invalidated = HashSet::new();
                        refresh_overlay_subtree_top_down(
                            self.layout,
                            self.snapshot,
                            overlay_element,
                            true,
                            self.viewport,
                            self.env,
                            self.paths,
                            self.motion,
                            &index,
                            &cascade_env,
                            &mut pass2_invalidated,
                        )?;
                        if !pass2_invalidated.is_empty() {
                            relayout_overlay_root(
                                self.layout,
                                root,
                                spec.frame,
                                placed.measure_caps,
                                self.viewport,
                                self.env.direction(),
                                shaper,
                            )?;
                            if spec.frame != OverlayFrame::Window {
                                let size =
                                    self.layout.tree.layout(root).map_err(layout_error)?.size;
                                placed.rect.width = size.width;
                                placed.rect.height = size.height;
                            }
                        }
                    }
                }
            }
        }
        if self.layout.size_conditions {
            let viewport = self.viewport;
            let direction = self.env.direction();
            let frame = spec.frame;
            let caps = placed.measure_caps;
            let relaid_out = self.layout.resolve_overlay_size_conditions(
                self.snapshot,
                overlay_element,
                viewport,
                self.env,
                self.paths,
                self.motion,
                shaper,
                |layout, shaper| {
                    relayout_overlay_root(layout, root, frame, caps, viewport, direction, shaper)
                },
            )?;
            if relaid_out && frame != OverlayFrame::Window {
                let size = self.layout.tree.layout(root).map_err(layout_error)?.size;
                placed.rect.width = size.width;
                placed.rect.height = size.height;
            }
        }
        Ok(())
    }

    /// 解析 overlay 的锚点：虚拟点是零尺寸矩形，关系锚点读取已发射元素的
    /// 最终场景矩形与同一帧的有效裁剪。目标不在场景里是显式错误。
    fn resolve_anchor(
        &self,
        spec: &OverlaySpec,
        scene: &Scene,
    ) -> Result<Option<AnchorGeometry>, SceneError> {
        let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
        if let Some(point) = spec.point {
            let rect = Rect::new(point.x, point.y, 0.0, 0.0);
            let visible = anchor_visible(rect, viewport);
            return Ok(Some(AnchorGeometry { rect, visible }));
        }
        if let Some(anchor) = spec.anchor {
            return scene
                .node(anchor)
                .map(|element| {
                    let target_rect = element.target_visual_bounds();
                    let clip_aabb = scene.property_trees().clips.get(element.clip_id).world_aabb;
                    Some(AnchorGeometry {
                        rect: target_rect,
                        visible: element.resolved_style().is_css_visible()
                            && anchor_visible(target_rect, clip_aabb),
                    })
                })
                .ok_or(SceneError::MissingAnchor {
                    node: spec.node,
                    anchor,
                });
        }
        Ok(None)
    }

    /// 若独立测量 overlay 子树存在布局/固定包含块动画，则求解并缓存其 L2 目标布局与放置矩形；
    /// 静止浮层则主动清理过期条目，避免受页面无关动画干扰。
    fn ensure_overlay_target_layout(
        &mut self,
        root: TaffyNodeId,
        spec: &OverlaySpec,
        anchor: Option<AnchorGeometry>,
        shaper: &mut TextShaper,
    ) -> Result<Option<Rect>, SceneError> {
        let subtree = super::motion_pass::collect_taffy_subtree(&self.layout.tree, root);
        let any_animated = subtree.iter().any(|&tnode| {
            self.layout.meta.get(&tnode).is_some_and(|meta| {
                meta.target_style
                    .as_ref()
                    .is_some_and(|ts| meta.style.as_ref() != Some(ts))
                    || meta.order != meta.target_order
                    || meta
                        .target_text
                        .as_ref()
                        .is_some_and(|tt| meta.text.as_ref() != Some(tt))
                    || meta.target_resolved.is_some_and(|tr| {
                        meta.resolved.is_some_and(|cr| {
                            cr.layout_containment_key() != tr.layout_containment_key()
                        })
                    })
            })
        });
        if !any_animated {
            super::motion_pass::clear_target_subtree(self.layout, &subtree);
            self.layout.target_overlay_rects.remove(&root);
            return Ok(None);
        }
        let placement_key = spec.placement_key();
        if let Some(&(cached_key, cached_anchor, cached_rect)) =
            self.layout.target_overlay_rects.get(&root)
            && cached_key == placement_key
            && cached_anchor == anchor
            && self.layout.target_layout_rects.contains_key(&root)
        {
            return Ok(Some(cached_rect));
        }
        let target_root_base = self
            .layout
            .meta
            .get(&root)
            .and_then(|meta| meta.target_style.clone().or_else(|| meta.style.clone()))
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay root has no declared layout style"),
            })?;
        let mut swapped: Vec<TaffyNodeId> = Vec::new();
        for &tnode in &subtree {
            let Some(meta) = self.layout.meta.get(&tnode) else {
                continue;
            };
            let mut touched = false;
            if let Some(ref ts) = meta.target_style
                && meta.style.as_ref() != Some(ts)
            {
                self.layout
                    .tree
                    .set_style(tnode, ts.clone())
                    .map_err(layout_error)?;
                touched = true;
            }
            if meta.order != meta.target_order {
                self.layout
                    .tree
                    .set_order(tnode, meta.target_order)
                    .map_err(layout_error)?;
                touched = true;
            }
            if let Some(ref tt) = meta.target_text
                && meta.text.as_ref() != Some(tt)
            {
                self.layout
                    .tree
                    .set_node_context(tnode, Some(tt.clone()))
                    .map_err(layout_error)?;
                touched = true;
            }
            if let Some(tr) = meta.target_resolved {
                let (fixed_cb, abs_cb, contain) = tr.layout_containment_key();
                if self
                    .layout
                    .tree
                    .set_layout_roles(tnode, fixed_cb, abs_cb, contain)
                    .map_err(layout_error)?
                {
                    touched = true;
                }
            }
            if touched {
                swapped.push(tnode);
            }
        }
        let placed = self.place_overlay_with_base(root, target_root_base, spec, anchor, shaper);
        let snapped = match &placed {
            Ok(_) => super::motion_pass::snapshot_target_subtree(self.layout, &subtree),
            Err(_) => Ok(()),
        };
        for &tnode in &swapped {
            let Some(meta) = self.layout.meta.get(&tnode) else {
                continue;
            };
            if let Some(ref cur_style) = meta.style {
                self.layout
                    .tree
                    .set_style(tnode, cur_style.clone())
                    .map_err(layout_error)?;
            }
            self.layout
                .tree
                .set_order(tnode, meta.order)
                .map_err(layout_error)?;
            if let Some(ref cur_text) = meta.text {
                self.layout
                    .tree
                    .set_node_context(tnode, Some(cur_text.clone()))
                    .map_err(layout_error)?;
            }
            if let Some(cur_resolved) = meta.resolved {
                let (fixed_cb, abs_cb, contain) = cur_resolved.layout_containment_key();
                self.layout
                    .tree
                    .set_layout_roles(tnode, fixed_cb, abs_cb, contain)
                    .map_err(layout_error)?;
            }
        }
        let target_rect = placed?.rect;
        snapped?;
        self.layout
            .target_overlay_rects
            .insert(root, (placement_key, anchor, target_rect));
        Ok(Some(target_rect))
    }

    /// 独立测量并放置一个 overlay 根，返回最终矩形、解析结果、最终测量上限与重算节点数。
    fn place_overlay(
        &mut self,
        root: TaffyNodeId,
        spec: &OverlaySpec,
        anchor: Option<AnchorGeometry>,
        shaper: &mut TextShaper,
    ) -> Result<PlacedOverlay, SceneError> {
        let base = self
            .layout
            .meta
            .get(&root)
            .and_then(|meta| meta.style.clone())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay root has no declared layout style"),
            })?;
        self.place_overlay_with_base(root, base, spec, anchor, shaper)
    }

    /// 按给定的根基准样式 `base` 测量并放置一个 overlay 根（当前态与 L2 目标态共用同一单源实现）。
    fn place_overlay_with_base(
        &mut self,
        root: TaffyNodeId,
        base: taffy::prelude::Style,
        spec: &OverlaySpec,
        anchor: Option<AnchorGeometry>,
        shaper: &mut TextShaper,
    ) -> Result<PlacedOverlay, SceneError> {
        let layout = &mut *self.layout;
        let viewport = self.viewport;
        let (rect, placement, measure_caps) = {
            let tree = &mut layout.tree;
            if spec.frame == OverlayFrame::Window {
                let mut style = base.clone();
                style.size.width = taffy::style::Dimension::length(viewport.width());
                style.size.height = taffy::style::Dimension::length(viewport.height());
                if tree.style(root).map_err(layout_error)? != &style {
                    tree.set_style(root, style).map_err(layout_error)?;
                }
                let fixed_icb_dir = taffy_direction(self.env.direction());
                tree.compute_layout_with_viewport(
                    root,
                    TaffySize {
                        width: AvailableSpace::MaxContent,
                        height: AvailableSpace::MaxContent,
                    },
                    TaffySize {
                        width: viewport.width(),
                        height: viewport.height(),
                    },
                    fixed_icb_dir,
                    |inputs, _node, context, style, calcs| {
                        measure_leaf(shaper, inputs, context, style, calcs)
                    },
                )
                .map_err(layout_error)?;
                (
                    Rect::new(0.0, 0.0, viewport.width(), viewport.height()),
                    ResolvedPlacement::window_frame(viewport),
                    OverlayMeasureCaps::default(),
                )
            } else {
                let direction = self.env.direction();
                let mut final_caps = OverlayMeasureCaps::default();
                let (rect, placement) = place(
                    spec,
                    anchor,
                    viewport,
                    direction,
                    |cap_width, cap_height| {
                        final_caps = OverlayMeasureCaps {
                            width: cap_width,
                            height: cap_height,
                        };
                        let mut style = base.clone();
                        if let Some(cap) = cap_width {
                            style.max_size.width = cap_max_size(style.max_size.width, cap);
                        }
                        if let Some(cap) = cap_height {
                            style.max_size.height = cap_max_size(style.max_size.height, cap);
                        }
                        if tree.style(root).map_err(layout_error)? != &style {
                            tree.set_style(root, style).map_err(layout_error)?;
                        }
                        let fixed_icb_dir = taffy_direction(direction);
                        tree.compute_layout_with_viewport(
                            root,
                            TaffySize {
                                width: AvailableSpace::MaxContent,
                                height: AvailableSpace::MaxContent,
                            },
                            TaffySize {
                                width: viewport.width(),
                                height: viewport.height(),
                            },
                            fixed_icb_dir,
                            |inputs, _node, context, style, calcs| {
                                measure_leaf(shaper, inputs, context, style, calcs)
                            },
                        )
                        .map_err(layout_error)?;
                        let size = tree.layout(root).map_err(layout_error)?.size;
                        Ok((size.width, size.height))
                    },
                )?;
                (rect, placement, final_caps)
            }
        };
        let nodes = count_nodes(&self.layout.tree, root);
        Ok(PlacedOverlay {
            rect,
            placement,
            measure_caps,
            nodes,
        })
    }

    /// 刷新一棵独立放置子树（intrinsic overlay）内全部节点的托管包含块映射。
    pub(super) fn refresh_bases_subtree(&mut self, root: TaffyNodeId) -> Result<(), SceneError> {
        let mut nodes = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            nodes.push(node);
            for child in self.layout.tree.children(node).map_err(layout_error)? {
                stack.push(child);
            }
        }
        for &node in &nodes {
            self.bases.remove(&node);
        }
        for node in nodes {
            for &hoisted in self
                .layout
                .tree
                .hoisted_children(node)
                .map_err(layout_error)?
            {
                self.bases.insert(hoisted, node);
            }
        }
        Ok(())
    }
}

/// 全量发射后阶段：组装展示列表、建 `node_index`、嫁接 Presence/旧式退出幽灵、建空间索引并发射行带。
#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_full_emit(
    scene: &mut Scene,
    collected: &CollectedTree,
    hidden_overlay_nodes: std::collections::HashSet<NodeId>,
    overlay_nodes: u64,
    layout: &mut RetainedLayout,
    motion: &mut Motion,
    pre_summary: super::motion_pass::PreLayoutMotionSummary,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    shaper: &mut TextShaper,
    palette: crate::palette::RenderPalette,
) -> Result<Vec<Option<u32>>, SceneError> {
    let (display_list, old_to_new) = assemble_display_list(
        collected,
        Arc::make_mut(&mut scene.property_trees),
        Arc::make_mut(&mut scene.elements),
        Arc::make_mut(&mut scene.visible),
    );
    scene.display_list = display_list;
    scene.live_display_item_count = scene.display_list.items.len();
    let order_unchanged = old_to_new.len() == scene.elements.len()
        && scene.node_index.len() == scene.elements.len()
        && old_to_new
            .iter()
            .enumerate()
            .all(|(i, &mapped)| mapped == Some(i as u32));
    if !order_unchanged {
        let idx_map = Arc::make_mut(&mut scene.node_index);
        idx_map.clear();
        idx_map.reserve(scene.elements.len());
        for (idx, el) in scene.elements.iter().enumerate() {
            idx_map.insert(el.id(), idx as u32);
        }
    }
    let snap_targets = super::scroll_snap::collect_snap_targets(scene);
    scene.snap_targets = if snap_targets.is_empty() {
        super::paint_record::empty_snap_targets_arc()
    } else {
        Arc::new(snap_targets)
    };
    scene.hidden_overlay_nodes = if hidden_overlay_nodes.is_empty() {
        super::paint_record::empty_hidden_nodes_arc()
    } else {
        Arc::new(hidden_overlay_nodes)
    };
    let nodes_emitted = (scene.elements.len() + scene.pseudo_elements.len()) as u64;
    scene.layout_stats = scene
        .layout_stats
        .with_overlay_nodes(overlay_nodes)
        .with_nodes_emitted(nodes_emitted);
    if layout.any_presence_nodes || !motion.presence_is_empty() {
        motion.presence.retain_live_records(scene, layout, snapshot);
    }
    motion.retain(scene, layout);
    let now_ms = motion.ticker().now_millis_f64();
    let (presence_exiting, presence_deadline_ms) =
        if layout.any_presence_nodes || !motion.presence_is_empty() {
            motion.presence.render_and_graft_ghosts(
                scene,
                &mut motion.engine,
                now_ms,
                env,
                viewport,
                shaper,
                palette,
            )?
        } else {
            (Vec::new(), None)
        };
    motion.append_exits(scene);
    scene
        .display_list
        .rebuild_derived_indices(viewport, &scene.property_trees);
    motion.finish(scene, pre_summary, presence_exiting, presence_deadline_ms);
    emit_row_bands(layout, snapshot, scene)?;
    Ok(old_to_new)
}

/// 发射快照声明的窗口化行带视口信息。
pub(super) fn emit_row_bands(
    layout: &RetainedLayout,
    snapshot: &PresentationSnapshot,
    scene: &mut Scene,
) -> Result<(), SceneError> {
    if snapshot.row_bands().is_empty() {
        return Ok(());
    }
    let mut element_index = HashMap::new();
    for (index, element) in scene.elements.iter().enumerate() {
        element_index.insert(element.id(), index);
    }
    for band in snapshot.row_bands() {
        let Some(&index) = element_index.get(&band.top()) else {
            if scene.hidden_overlay_nodes.contains(&band.top())
                || layout.is_in_display_none_subtree(band.top())
            {
                continue;
            }
            return Err(SceneError::Layout {
                message: String::from("a row band lost its top spacer"),
            });
        };
        let element = &scene.elements[index];
        let viewport = band_viewport(scene, &element_index, element);
        let content_top = element.content_rect().y;
        Arc::make_mut(&mut scene.row_bands).push(SceneRowBand {
            key: band.key(),
            container: viewport.container,
            top: content_top,
            local_top: content_top - viewport.top,
            row_height: band.row_height().resolve(element.resolved.font_size()),
            first_row: band.first_row(),
            total_rows: band.total_rows(),
            viewport_height: viewport.height,
            offset: viewport.offset,
        });
    }
    Ok(())
}

/// 为 S06 Presence `inert` 退出幽灵微场景发射独立的 `DisplayList` 与属性树。
#[cfg_attr(not(feature = "motion"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_ghost_scene(
    layout: &mut RetainedLayout,
    motion: &mut Motion,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    shaper: &mut TextShaper,
    palette: crate::palette::RenderPalette,
    root_id: NodeId,
    overlay_state: Option<OverlayGhostState>,
    fixed_cb: Option<super::build::GhostFixedCb>,
    last_origin: Point,
    last_fixed_static_origin: Point,
    anchor_shift: &mut GhostAnchorShift,
) -> Result<Scene, SceneError> {
    let overlay_root = match overlay_state {
        Some(_) => Some(
            layout
                .element_node(root_id)
                .ok_or_else(|| SceneError::Layout {
                    message: String::from("an exiting overlay ghost lost its layout root"),
                })?,
        ),
        None => None,
    };
    if let (Some(ov_node), Some(ov_state)) = (overlay_root, overlay_state) {
        let mut style = layout.tree.style(ov_node).map_err(layout_error)?.clone();
        if ov_state.is_window_frame {
            style.size.width = taffy::style::Dimension::length(viewport.width());
            style.size.height = taffy::style::Dimension::length(viewport.height());
        } else {
            if let Some(cap) = ov_state.measure_caps.width {
                style.max_size.width = cap_max_size(style.max_size.width, cap);
            }
            if let Some(cap) = ov_state.measure_caps.height {
                style.max_size.height = cap_max_size(style.max_size.height, cap);
            }
        }
        if layout.tree.style(ov_node).map_err(layout_error)? != &style {
            layout
                .tree
                .set_style(ov_node, style)
                .map_err(layout_error)?;
        }
        let fixed_icb_dir = taffy_direction(env.direction());
        layout
            .tree
            .compute_layout_with_viewport(
                ov_node,
                TaffySize {
                    width: AvailableSpace::MaxContent,
                    height: AvailableSpace::MaxContent,
                },
                TaffySize {
                    width: viewport.width(),
                    height: viewport.height(),
                },
                fixed_icb_dir,
                |inputs, _node, context, style, calcs| {
                    measure_leaf(shaper, inputs, context, style, calcs)
                },
            )
            .map_err(layout_error)?;
    }
    let bases = super::scroll::hoisted_bases(layout)?;
    let plan = super::scroll::plan(layout, viewport, env, &bases, shaper);
    let viewport_rect = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
    let mut scene = Scene {
        id: next_scene_id(),
        key: SceneKey::new(
            snapshot.revision(),
            env.env_generation(),
            paths.generation(),
        )
        .with_asset_versions(env.icons().version(), env.images().version()),
        palette,
        viewport,
        direction: env.direction(),
        content_extent: viewport_rect,
        scroll_offset: 0,
        max_scroll_offset: 0,
        scroll_containers: Arc::new(Vec::new()),
        scroll_container_index: super::paint_record::empty_scroll_container_index_arc(),
        snap_targets: super::paint_record::empty_snap_targets_arc(),
        scrollbars: Arc::new(Vec::new()),
        elements: Arc::new(Vec::new()),
        node_index: Arc::new(HashMap::new()),
        pseudo_elements: Arc::new(Vec::new()),
        visible: Arc::new(Vec::new()),
        property_trees: Arc::new(PropertyTrees::new(viewport)),
        display_list: DisplayList::default(),
        live_display_item_count: 0,
        row_bands: Arc::new(Vec::new()),
        decorations: Arc::new(Vec::new()),
        caret_visible: false,
        layout_stats: LayoutStats::default(),
        a11y_generation: 0,
        patch_manifest: None,
        animating: false,
        frame_delay: None,
        compositor_plan: super::compositor::CompositorMotionPlan::default(),
        exiting_overlay_roots: Vec::new(),
        entered_overlay_roots: Vec::new(),
        exited_overlay_roots: Vec::new(),
        hidden_overlay_nodes: Arc::new(std::collections::HashSet::new()),
    };
    let mut collected = CollectedTree::default();
    let emit_root = overlay_root.unwrap_or(layout.root);
    let mut viewport_icb_roots = std::collections::HashSet::new();
    let mut target_viewport_icb_roots = std::collections::HashSet::new();
    if overlay_root.is_none_or(|ov| !layout.tree.establishes_fixed_cb(ov)) {
        viewport_icb_roots.insert(emit_root);
    }
    if overlay_root.is_none_or(|ov| !layout.node_target_establishes_fixed_cb(ov)) {
        target_viewport_icb_roots.insert(emit_root);
    }
    // 非 overlay 幽灵统一复用卸载前记录的最近 `establishes_fixed_cb` 祖先变换帧（无此类祖先时为
    // 视口原点）：普通流/绝对定位根与 `position: fixed` 根/后代共用同一祖先 padding-box 坐标系，
    // 既保持非恒等祖先变换（平移/缩放/旋转）连续不撕裂，又对 `position: fixed` 的 `auto` 轴按轴门控。
    let (fixed_icb_tid, fixed_icb_offset) = match fixed_cb {
        Some(cb) if overlay_root.is_none() => match cb.transform.pure_translation() {
            Some(offset) => (TransformId::ROOT, offset),
            None => {
                let tid = Arc::make_mut(&mut scene.property_trees).transforms.push(
                    TransformId::ROOT,
                    None,
                    cb.transform,
                    cb.transform,
                    true,
                    false,
                    false,
                );
                (tid, Point::ZERO)
            }
        },
        _ => (TransformId::ROOT, Point::ZERO),
    };
    let mut ghost_fixed_static_shift: Option<GhostFixedStaticShift> = None;
    let (non_overlay_tid, non_overlay_origin) = if overlay_root.is_none() {
        let ghost_node = layout.element_node(root_id);
        let flow_last = fixed_cb.map_or(last_origin, |cb| cb.local_origin);
        let fixed_last = fixed_cb.map_or(last_fixed_static_origin, |cb| cb.fixed_static_origin);
        match ghost_node {
            Some(node) => {
                let loc = layout.tree.layout(node).map_err(layout_error)?.location;
                let style = layout.tree.style(node).map_err(layout_error)?;
                let is_hidden = style.display == taffy::prelude::Display::None;
                let (cur_shift, cur_origin) = if style.position == taffy::prelude::Position::Fixed {
                    let (static_x, static_y) = Emitter::fixed_static_axes(style);
                    let sx = if static_x {
                        match anchor_shift.fixed_static_x {
                            Some(v) => v,
                            None => {
                                let v = fixed_last.x - loc.x;
                                if !is_hidden {
                                    anchor_shift.fixed_static_x = Some(v);
                                }
                                v
                            }
                        }
                    } else {
                        0.0
                    };
                    let sy = if static_y {
                        match anchor_shift.fixed_static_y {
                            Some(v) => v,
                            None => {
                                let v = fixed_last.y - loc.y;
                                if !is_hidden {
                                    anchor_shift.fixed_static_y = Some(v);
                                }
                                v
                            }
                        }
                    } else {
                        0.0
                    };
                    (Point::new(sx, sy), fixed_icb_offset)
                } else {
                    let flow_shift = match anchor_shift.flow {
                        Some(pt) => pt,
                        None => {
                            let pt = Point::new(flow_last.x - loc.x, flow_last.y - loc.y);
                            if !is_hidden {
                                anchor_shift.flow = Some(pt);
                            }
                            pt
                        }
                    };
                    let sx = match anchor_shift.fixed_static_x {
                        Some(v) => v,
                        None => {
                            let v = fixed_last.x - loc.x;
                            if !is_hidden {
                                anchor_shift.fixed_static_x = Some(v);
                            }
                            v
                        }
                    };
                    let sy = match anchor_shift.fixed_static_y {
                        Some(v) => v,
                        None => {
                            let v = fixed_last.y - loc.y;
                            if !is_hidden {
                                anchor_shift.fixed_static_y = Some(v);
                            }
                            v
                        }
                    };
                    (
                        Point::new(sx, sy),
                        Point::new(
                            fixed_icb_offset.x + flow_shift.x,
                            fixed_icb_offset.y + flow_shift.y,
                        ),
                    )
                };
                let target_style = layout
                    .meta
                    .get(&node)
                    .and_then(|m| m.target_style.as_ref())
                    .unwrap_or(style);
                let target_loc = layout
                    .target_layout_rects
                    .get(&node)
                    .map_or(Point::new(loc.x, loc.y), |tb| {
                        Point::new(tb.rect.x, tb.rect.y)
                    });
                let target_shift = if target_style.position == taffy::prelude::Position::Fixed {
                    let (target_sx, target_sy) = Emitter::fixed_static_axes(target_style);
                    let sx = if target_sx {
                        anchor_shift
                            .fixed_static_x
                            .unwrap_or(fixed_last.x - target_loc.x)
                    } else {
                        0.0
                    };
                    let sy = if target_sy {
                        anchor_shift
                            .fixed_static_y
                            .unwrap_or(fixed_last.y - target_loc.y)
                    } else {
                        0.0
                    };
                    Point::new(sx, sy)
                } else {
                    let sx = anchor_shift
                        .fixed_static_x
                        .unwrap_or(fixed_last.x - target_loc.x);
                    let sy = anchor_shift
                        .fixed_static_y
                        .unwrap_or(fixed_last.y - target_loc.y);
                    Point::new(sx, sy)
                };
                if cur_shift != Point::ZERO || target_shift != Point::ZERO {
                    ghost_fixed_static_shift = Some(GhostFixedStaticShift {
                        root_node: node,
                        current: cur_shift,
                        target: target_shift,
                    });
                }
                (fixed_icb_tid, cur_origin)
            }
            None => (fixed_icb_tid, fixed_icb_offset),
        }
    } else {
        (TransformId::ROOT, Point::ZERO)
    };
    let stacking = Stacking::new(snapshot, env, layout)?;
    let mut emitter = Emitter {
        layout,
        motion,
        plan,
        snapshot,
        env,
        paths,
        viewport,
        elements: snapshot.elements().map(|e| (e.id(), e)).collect(),
        bases,
        viewport_icb_roots,
        target_viewport_icb_roots,
        fixed_icb_tid,
        fixed_icb_offset,
        ghost_fixed_static_shift,
        origins: HashMap::new(),
        cb_frames: HashMap::new(),
        active_clip_paths: Vec::new(),
        emit_records: HashMap::new(),
        stacking,
    };
    if let (Some(ov_node), Some(ov_state)) = (overlay_root, overlay_state) {
        emitter.refresh_bases_subtree(ov_node)?;
        emitter.refresh_scroll_plan(ov_node, shaper);
        let ov_layout = emitter.layout.tree.layout(ov_node).map_err(layout_error)?;
        let is_hidden = emitter
            .layout
            .tree
            .style(ov_node)
            .map_err(layout_error)?
            .display
            == taffy::prelude::Display::None;
        // `<overlay>` 幽灵直接在真实视口坐标 `origin` 处发射（外层嫁接不叠平移），
        // 使视口裁剪与无变换浮层内的 `position: fixed` 子元素均与存活 `emit_unit` 保持一致。
        let origin = match anchor_shift.flow {
            Some(pt) => pt,
            None => {
                let pt = Point::new(
                    last_origin.x - ov_layout.location.x,
                    last_origin.y - ov_layout.location.y,
                );
                if !is_hidden {
                    anchor_shift.flow = Some(pt);
                }
                pt
            }
        };
        let rect = Rect::new(
            origin.x + ov_layout.location.x,
            origin.y + ov_layout.location.y,
            ov_layout.size.width,
            ov_layout.size.height,
        );
        let clip = intersect_rect(viewport_rect, rect);
        let local_origin = if ov_state.is_window_frame {
            ResolvedPlacement::window_frame(viewport).transform_origin()
        } else {
            super::overlay::transform_origin_for(
                ov_state.placement.side(),
                ov_state.placement.align(),
                env.direction(),
                ov_layout.size.width,
                ov_layout.size.height,
            )
        };
        if let Some(idx) = emitter.emit_node(
            ov_node,
            origin,
            origin,
            None,
            clip,
            TransformId::ROOT,
            origin,
            TargetParentFrame::new(TransformId::ROOT, origin),
            ClipId::ROOT,
            ClipId::ROOT,
            EffectId::ROOT,
            false,
            true,
            false,
            Cursor::Default,
            false,
            1.0,
            Some(local_origin),
            &[],
            shaper,
            &mut scene,
            &mut collected,
            SceneLayer::Overlay,
        )? {
            if ov_state.is_window_frame
                && let Some(pe) = collected.nodes[idx as usize].paint_element.as_mut()
            {
                Arc::make_mut(pe).window_frame_overlay = true;
            }
            collected.content_roots.push(idx);
        }
    } else {
        emitter.emit_node(
            emit_root,
            non_overlay_origin,
            non_overlay_origin,
            None,
            viewport_rect,
            non_overlay_tid,
            non_overlay_origin,
            TargetParentFrame::new(non_overlay_tid, non_overlay_origin),
            ClipId::ROOT,
            ClipId::ROOT,
            EffectId::ROOT,
            false,
            false,
            false,
            Cursor::Default,
            false,
            1.0,
            None,
            &[],
            shaper,
            &mut scene,
            &mut collected,
            SceneLayer::Content,
        )?;
    }
    let (display_list, old_to_new) = assemble_display_list(
        &collected,
        Arc::make_mut(&mut scene.property_trees),
        Arc::make_mut(&mut scene.elements),
        Arc::make_mut(&mut scene.visible),
    );
    scene.display_list = display_list;
    scene.live_display_item_count = scene.display_list.items.len();
    let order_unchanged = old_to_new.len() == scene.elements.len()
        && scene.node_index.len() == scene.elements.len()
        && old_to_new
            .iter()
            .enumerate()
            .all(|(i, &mapped)| mapped == Some(i as u32));
    if !order_unchanged {
        let idx_map = Arc::make_mut(&mut scene.node_index);
        idx_map.clear();
        idx_map.reserve(scene.elements.len());
        for (idx, el) in scene.elements.iter().enumerate() {
            idx_map.insert(el.id(), idx as u32);
        }
    }
    scene
        .display_list
        .rebuild_derived_indices(viewport, &scene.property_trees);
    let _ = ScrollOffset::ZERO;
    Ok(scene)
}

/// 按已锁定的浮层框架与测量上限重跑单棵 `<overlay>` 根的 Taffy 布局。
fn relayout_overlay_root(
    layout: &mut RetainedLayout,
    root: TaffyNodeId,
    frame: OverlayFrame,
    caps: OverlayMeasureCaps,
    viewport: Viewport,
    direction: zenui_style::Direction,
    shaper: &mut TextShaper,
) -> Result<(), SceneError> {
    let base = layout
        .meta
        .get(&root)
        .and_then(|meta| meta.style.clone())
        .ok_or_else(|| SceneError::Layout {
            message: String::from("an overlay root has no declared layout style"),
        })?;
    let mut style = base;
    if frame == OverlayFrame::Window {
        style.size.width = taffy::style::Dimension::length(viewport.width());
        style.size.height = taffy::style::Dimension::length(viewport.height());
    } else {
        if let Some(cap) = caps.width {
            style.max_size.width = cap_max_size(style.max_size.width, cap);
        }
        if let Some(cap) = caps.height {
            style.max_size.height = cap_max_size(style.max_size.height, cap);
        }
    }
    if layout.tree.style(root).map_err(layout_error)? != &style {
        layout.tree.set_style(root, style).map_err(layout_error)?;
    }
    layout
        .tree
        .compute_layout_with_viewport(
            root,
            TaffySize {
                width: AvailableSpace::MaxContent,
                height: AvailableSpace::MaxContent,
            },
            TaffySize {
                width: viewport.width(),
                height: viewport.height(),
            },
            taffy_direction(direction),
            |inputs, _node, context, style, calcs| {
                measure_leaf(shaper, inputs, context, style, calcs)
            },
        )
        .map_err(layout_error)
}

/// 进程级一次性驻留的 6 个浮层放置自定义属性句柄（固定名称，零每帧驻留增长）。
///
/// 若全局自定义属性驻留表已达容量上限，退化返回 `None`，避免渲染帧 panic。
fn overlay_feedback_prop_ids() -> Option<&'static [CustomPropId; 6]> {
    static IDS: OnceLock<Option<[CustomPropId; 6]>> = OnceLock::new();
    IDS.get_or_init(|| {
        Some([
            CustomPropId::intern("--anchor-width").ok()?,
            CustomPropId::intern("--anchor-height").ok()?,
            CustomPropId::intern("--available-width").ok()?,
            CustomPropId::intern("--available-height").ok()?,
            CustomPropId::intern("--transform-origin").ok()?,
            CustomPropId::intern("--arrow-offset").ok()?,
        ])
    })
    .as_ref()
}

/// 构造浮层放置结果回填的 6 条临时自定义属性值（直接注入 `ResolveInput`，不触碰全局 `VALUE_POOL`）。
fn overlay_feedback_props(
    placement: ResolvedPlacement,
    rect: Rect,
) -> Option<[(CustomPropId, String); 6]> {
    let ids = overlay_feedback_prop_ids()?;
    let (anchor_w, anchor_h) = placement
        .anchor_rect()
        .map_or((0.0, 0.0), |r| (r.width, r.height));
    let avail_w = placement.available_width();
    let avail_h = placement.available_height();
    let origin = placement.transform_origin();
    let arrow_offset = placement
        .anchor_rect()
        .and_then(|anchor| {
            arrow_center(
                placement.side(),
                rect,
                anchor,
                0.0,
                placement.arrow_padding(),
            )
        })
        .map_or(0.0, |pt| {
            if placement.side().is_vertical() {
                (pt.x - rect.x).max(0.0)
            } else {
                (pt.y - rect.y).max(0.0)
            }
        });
    Some([
        (ids[0], format!("{anchor_w}px")),
        (ids[1], format!("{anchor_h}px")),
        (ids[2], format!("{avail_w}px")),
        (ids[3], format!("{avail_h}px")),
        (ids[4], format!("{}px {}px", origin.x, origin.y)),
        (ids[5], format!("{arrow_offset}px")),
    ])
}

/// 自顶向下重解析单个 `<overlay>` 单元内的所有元素（在嵌套 `<overlay>` 根处停止）。
#[allow(clippy::too_many_arguments)]
fn refresh_overlay_subtree_top_down(
    layout: &mut RetainedLayout,
    snapshot: &PresentationSnapshot,
    element: &SnapshotElement,
    is_root: bool,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    motion: &Motion,
    index: &SnapshotIndex<'_>,
    cascade_env: &zenui_style::cascade::Environment,
    invalidated: &mut HashSet<TaffyNodeId>,
) -> Result<(), SceneError> {
    if !is_root && is_overlay_element(element) {
        return Ok(());
    }
    let size = SizeContext::viewport(viewport.width(), viewport.height());
    layout.refresh_overlay_feedback_element(
        snapshot,
        element,
        size,
        env,
        paths,
        motion,
        index,
        cascade_env,
        invalidated,
    )?;
    for child in element.children() {
        if let SnapshotNode::Element(child_el) = child {
            refresh_overlay_subtree_top_down(
                layout,
                snapshot,
                child_el,
                false,
                viewport,
                env,
                paths,
                motion,
                index,
                cascade_env,
                invalidated,
            )?;
        }
    }
    Ok(())
}

/// 把 Taffy 的最大尺寸限制到 `cap`；已有的更小长度上限保持不变。
fn cap_max_size(value: LengthPercentageAuto, cap: f32) -> LengthPercentageAuto {
    match value.expand() {
        ExpandedLengthPercentageAuto::Length(length) if length <= cap => value,
        _ => LengthPercentageAuto::length(cap),
    }
}
