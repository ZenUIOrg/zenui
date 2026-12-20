//! overlay 单元的独立测量、锚点解析与延迟发射。

use std::collections::HashMap;
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use taffy::Size as TaffySize;
use taffy::prelude::AvailableSpace;
use taffy::style::{ExpandedLengthPercentageAuto, LengthPercentageAuto};
use zenui_presentation::NodeId;
use zenui_style::Cursor;

use crate::SceneError;
use crate::layout::geometry::{Point, Rect};
use crate::layout::{layout_error, measure_leaf};
use crate::text::TextShaper;

use super::interaction::{InteractionPaths, SceneEnv};
use super::layout::{Emitter, intersect_rect};
use super::motion::{Motion, PaintMatrix};
use super::overlay::{
    AnchorGeometry, OverlayFrame, OverlaySpec, ResolvedPlacement, anchor_visible, place,
};
use super::property_tree::{ClipId, EffectId, PropertyTrees, TransformId};
use super::retained::{RetainedLayout, compute_layout, count_nodes};
use super::scroll::{ScrollOffset, band_viewport};
use super::stacking::{
    CollectedTree, LiftedRoot, PendingOverlay, SceneLayer, Stacking, assemble_display_list,
};
use super::style_interp::taffy_direction;
use super::{DisplayList, LayoutStats, Scene, SceneKey, SceneRowBand, next_scene_id};
use crate::layout::geometry::Viewport;
use zenui_presentation::PresentationSnapshot;

impl Emitter<'_> {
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
            let (rect, placement, nodes) = self.place_overlay(unit.node, &spec, anchor, shaper)?;
            *overlay_nodes += nodes;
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
                        scene.property_trees.transforms.push(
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
            if let Some(element) = scene
                .elements
                .iter_mut()
                .find(|element| element.id() == unit.id)
            {
                element.set_placement(placement);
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

    /// 独立测量并放置一个 overlay 根，返回最终矩形、解析结果与重算节点数。
    fn place_overlay(
        &mut self,
        root: TaffyNodeId,
        spec: &OverlaySpec,
        anchor: Option<AnchorGeometry>,
        shaper: &mut TextShaper,
    ) -> Result<(Rect, ResolvedPlacement, u64), SceneError> {
        let layout = &mut *self.layout;
        let base = layout
            .meta
            .get(&root)
            .and_then(|meta| meta.style.clone())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay root has no declared layout style"),
            })?;
        let viewport = self.viewport;
        let (rect, placement) = {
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
                )
            } else {
                let direction = self.env.direction();
                place(
                    spec,
                    anchor,
                    viewport,
                    direction,
                    |cap_width, cap_height| {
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
                )?
            }
        };
        let nodes = count_nodes(&self.layout.tree, root);
        Ok((rect, placement, nodes))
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
        scene.row_bands.push(SceneRowBand {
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
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_ghost_scene(
    layout: &mut RetainedLayout,
    motion: &mut Motion,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    shaper: &mut TextShaper,
    palette: crate::gpu::RenderPalette,
    is_overlay: bool,
) -> Result<Scene, SceneError> {
    let overlay_root = is_overlay
        .then(|| layout.overlays.first().map(|ov| ov.node))
        .flatten();
    if let Some(ov_node) = overlay_root {
        compute_layout(&mut layout.tree, ov_node, viewport, shaper)?;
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
        ),
        palette,
        viewport,
        direction: env.direction(),
        content_extent: viewport_rect,
        scroll_offset: 0,
        max_scroll_offset: 0,
        scroll_containers: Vec::new(),
        scrollbars: Vec::new(),
        elements: Vec::new(),
        pseudo_elements: Vec::new(),
        visible: Vec::new(),
        property_trees: PropertyTrees::new(viewport),
        display_list: DisplayList::default(),
        live_display_item_count: 0,
        row_bands: Vec::new(),
        decorations: Vec::new(),
        caret_visible: false,
        layout_stats: LayoutStats::default(),
        animating: false,
        frame_delay: None,
        exiting_overlay_roots: Vec::new(),
        entered_overlay_roots: Vec::new(),
        exited_overlay_roots: Vec::new(),
        hidden_overlay_nodes: std::collections::HashSet::new(),
    };
    let mut collected = CollectedTree::default();
    let emit_root = overlay_root.unwrap_or(layout.root);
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
        viewport_icb_roots: std::collections::HashSet::from([emit_root]),
        origins: HashMap::new(),
        cb_frames: HashMap::new(),
        active_clip_paths: Vec::new(),
        stacking,
    };
    if let Some(ov_node) = overlay_root {
        emitter.refresh_bases_subtree(ov_node)?;
        if let Some(idx) = emitter.emit_node(
            ov_node,
            Point::ZERO,
            Point::ZERO,
            None,
            viewport_rect,
            TransformId::ROOT,
            Point::ZERO,
            ClipId::ROOT,
            ClipId::ROOT,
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
            &mut scene,
            &mut collected,
            SceneLayer::Overlay,
        )? {
            collected.content_roots.push(idx);
        }
    } else {
        emitter.emit_node(
            emit_root,
            Point::ZERO,
            Point::ZERO,
            None,
            viewport_rect,
            TransformId::ROOT,
            Point::ZERO,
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
    scene.display_list = assemble_display_list(
        &collected,
        &mut scene.property_trees,
        &mut scene.elements,
        &mut scene.visible,
    );
    scene.live_display_item_count = scene.display_list.items.len();
    let _ = ScrollOffset::ZERO;
    Ok(scene)
}

/// 把 Taffy 的最大尺寸限制到 `cap`；已有的更小长度上限保持不变。
fn cap_max_size(value: LengthPercentageAuto, cap: f32) -> LengthPercentageAuto {
    match value.expand() {
        ExpandedLengthPercentageAuto::Length(length) if length <= cap => value,
        _ => LengthPercentageAuto::length(cap),
    }
}
