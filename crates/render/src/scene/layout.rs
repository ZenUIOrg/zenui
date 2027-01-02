//! 场景发射：从保留布局读取 Taffy 几何，产出元素、装饰、行带与视口索引。
//!
//! 发射始终覆盖全部已提交元素，与本次构建走了全量还是保留路径无关；
//! 命中、caret、UIA 边界与显露都读取同一份完整场景。
//!
//! 每个可见元素同时产出一份内容坐标的绘制载荷（[`PaintElement`]）。场景几何
//! 是内容坐标减去祖先滚动偏移；绘制载荷保持未平移坐标，每个条目另带这一帧的
//! 平移与裁剪，滚动只改变绘制时应用的平移，因此未变化的元素不会因为滚动而
//! 重写记录（ADR-0010 / ADR-0042 / ADR-0048）。
//!
//! 滚动容器逐层应用自己的偏移并裁剪到 padding box；后代元素的 `clip` 是
//! 祖先裁剪与这些 padding box 的交集。命中、脏矩形与辅助功能边界都读取
//! 同一份裁剪结果。intrinsic overlay 在页面内容之后独立放置，子树裁剪是
//! 视口与最终矩形的交集，并在放置后补算子树内的滚动容器。

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{NodeId, PresentationSnapshot, SnapshotElement};
use zenui_style::Cursor;
use zenui_style::cascade::PointerEventsVal;
use zenui_style::vocabulary::access_key_matches;

use crate::SceneError;
use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::{Point, Rect, Viewport};
use crate::layout::{content_box, content_box_rect, layout_error};
use crate::text::{CharRange, ShapedText, TextShaper};

use super::build::Kind;
use super::clip_path::{
    ResolvedClipPath, compute_world_paint_bounds, overflow_clip_shape, resolve_element_clip_path,
};
use super::interaction::{InteractionPaths, SceneEnv, hovered_self, pressed_self};
use super::layout_overlay::TargetParentFrame;
use super::motion::{Motion, PaintMatrix, SampledTransform};
use super::property_tree::{
    ClipId, ClipShape, EffectGroupKey, EffectId, PropertyTrees, TransformId,
};
use super::pseudo::{effective_input_text_style, emit_pseudo_node};
use super::retained::RetainedLayout;
use super::scroll::{
    DEFAULT_SCROLLBAR_WIDTH, ScrollAxis, ScrollContainer, ScrollOffset, ScrollPlan,
    emit_scroll_container, local_scrollbars_for,
};
use super::stacking::{
    CollectedNode, CollectedScrollbar, CollectedTree, PendingOverlay, SceneLayer, Stacking,
    dom_children, element_has_filter_op,
};
use super::style::{Intrinsic, visual};
use super::style_interp::{
    LocalRuns, content_clip, expand_for_text_overflow_effects, paint_bounds,
    placeholder_text_decorations, text_decorations,
};
use super::text_decoration::{
    PropagatedDecorationDraw, PropagatedDecorationSpec, add_edit_decorations,
    materialize_propagated_decorations, spec_for_element,
};
use super::{
    CaretStop, CharSpan, Decoration, DecorationKind, DisplayList, LayoutStats, PaintElement,
    PaintKey, Scene, SceneElement, SceneKey, display_text, next_scene_id, value_index,
};

/// 一个文本输入的已整形显示状态，供 run 与装饰共用。
///
/// `origin` 是内容坐标下的内容盒原点；发射时只整形一次，场景坐标由内容
/// 坐标统一平移得到。
struct EditView<'a> {
    element: &'a SnapshotElement,
    preedit: Option<CharRange>,
    composition: Option<(usize, usize)>,
    /// 显示的是占位符：它不属于值，caret 固定在值 0。
    placeholder: bool,
    shaped: ShapedText,
    origin: Point,
}

/// 包含块发射时记录的属性树帧，供托管绝对定位与变换内 `position: fixed` 后代查回。
#[derive(Clone, Copy)]
pub(super) struct CbFrame {
    pub(super) tid: TransformId,
    pub(super) offset: Point,
    pub(super) clip_id: ClipId,
    pub(super) cp_depth: usize,
    pub(super) legacy_clip: Rect,
}

pub(super) struct Emitter<'a> {
    /// overlay 放置会重排断开的子树，因此发射阶段持有可变布局。
    pub(super) layout: &'a mut RetainedLayout,
    /// 本帧的 paint 过渡与 overlay 进出场状态。
    pub(super) motion: &'a mut Motion,
    /// 发射前的滚动计划；overlay 放置后按最终布局补算其子树。
    pub(super) plan: ScrollPlan,
    pub(super) snapshot: &'a PresentationSnapshot,
    pub(super) env: &'a SceneEnv,
    pub(super) paths: &'a InteractionPaths,
    pub(super) viewport: Viewport,
    pub(super) elements: HashMap<NodeId, &'a SnapshotElement>,
    /// 绝对定位与变换内固定定位节点 → 它的包含块。
    pub(super) bases: HashMap<TaffyNodeId, TaffyNodeId>,
    /// 以视口为 `position: fixed` 初始包含块的布局根集合（页面合成根与每个独立测量的 intrinsic overlay 根）。
    pub(super) viewport_icb_roots: std::collections::HashSet<TaffyNodeId>,
    /// 目标态下以视口为 `position: fixed` 初始包含块的布局根集合。
    pub(super) target_viewport_icb_roots: std::collections::HashSet<TaffyNodeId>,
    /// `viewport_icb_roots` 托管的 `position: fixed` 节点基准变换帧（主场景为 `(ROOT, ZERO)`）。
    pub(super) fixed_icb_tid: TransformId,
    pub(super) fixed_icb_offset: Point,
    /// 非 overlay 退场幽灵根的静态定位补偿（当前帧与 L2 目标帧独立），供提升至合成根的 `position: fixed` 根与后代按轴链回补。
    pub(super) ghost_fixed_static_shift: Option<super::layout_overlay::GhostFixedStaticShift>,
    /// 已发射节点的边框盒原点（场景坐标与内容坐标），按 Taffy 节点索引。
    pub(super) origins: HashMap<TaffyNodeId, (Point, Point)>,
    /// 已发射包含块的属性树帧，供脱离流后代解析变换与裁剪链。
    pub(super) cb_frames: HashMap<TaffyNodeId, CbFrame>,
    /// 当前 DOM 祖先栈上激活的 `clip-path`（用于向脱离 `overflow` 链的定位后代补挂 DOM 祖先 `clip-path`）。
    pub(super) active_clip_paths: Vec<(EffectId, TransformId, Point, Arc<ResolvedClipPath>)>,
    /// 全量发射期间记录的逐节点上下文，供 S07 增量发射基线索引复用。
    pub(super) emit_records: HashMap<TaffyNodeId, super::incremental::NodeEmitRecord>,
    /// 窗口 overlay 提升与关闭子树集合。
    pub(super) stacking: Stacking,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    layout: &mut RetainedLayout,
    motion: &mut Motion,
    pre_summary: super::motion_pass::PreLayoutMotionSummary,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    shaper: &mut TextShaper,
    stats: LayoutStats,
    palette: crate::palette::RenderPalette,
) -> Result<super::incremental::FullEmitOutput, SceneError> {
    let bases = super::scroll::hoisted_bases(layout)?;
    // 滚动计划只读页面布局；intrinsic overlay 子树与页面根断开，稍后按
    // 放置后的几何单独补算。
    let plan = super::scroll::plan(layout, viewport, env, &bases, shaper);
    // Taffy 把尺寸对齐到整像素；内容范围仍报告 viewport 的精确逻辑宽度，
    // 并把高度夹到不低于 viewport，保持公开不变式。
    let content_extent = Rect::new(0.0, 0.0, viewport.width(), plan.root_content_height);
    let max_scroll_offset = plan.root_max;
    let scroll_offset = plan.root_offset;
    let viewport_rect = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
    let est_nodes = layout.nodes.len();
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
        content_extent,
        scroll_offset,
        max_scroll_offset,
        scroll_containers: Arc::new(Vec::with_capacity(1)),
        scroll_container_index: super::paint_record::empty_scroll_container_index_arc(),
        snap_targets: super::paint_record::empty_snap_targets_arc(),
        scrollbars: super::paint_record::empty_scrollbars_arc(),
        elements: Arc::new(Vec::with_capacity(est_nodes)),
        node_index: Arc::new(HashMap::with_capacity(est_nodes)),
        pseudo_elements: super::paint_record::empty_pseudo_elements_arc(),
        visible: Arc::new(Vec::with_capacity(est_nodes)),
        property_trees: Arc::new(PropertyTrees::new(viewport)),
        display_list: DisplayList::default(),
        live_display_item_count: 0,
        row_bands: super::paint_record::empty_row_bands_arc(),
        decorations: super::paint_record::empty_decorations_arc(),
        caret_visible: true,
        layout_stats: stats,
        a11y_generation: 0,
        patch_manifest: None,
        animating: false,
        frame_delay: None,
        compositor_plan: super::compositor::CompositorMotionPlan::default(),
        exiting_overlay_roots: Vec::new(),
        entered_overlay_roots: Vec::new(),
        exited_overlay_roots: Vec::new(),
        hidden_overlay_nodes: super::paint_record::empty_hidden_nodes_arc(),
    };
    // 窗口根本身是一个隐式垂直滚动容器：padding box 是视口，水平轴裁剪
    // 但不可滚动（整页水平滚动不在当前契约内）。
    let root_scroll_style = super::scroll_snap::root_propagated_scroll_style(layout);
    Arc::make_mut(&mut scene.scroll_containers).push(
        ScrollContainer::new(
            None,
            viewport_rect,
            viewport_rect,
            viewport.width(),
            plan.root_content_height,
            ScrollOffset::new(0, scroll_offset),
            ScrollOffset::new(0, max_scroll_offset),
            zenui_style::Overflow::Hidden,
            zenui_style::Overflow::Auto,
            DEFAULT_SCROLLBAR_WIDTH,
            SceneLayer::Content,
        )
        .with_target_reveal(viewport_rect, ScrollOffset::new(0, plan.root_target_max))
        .with_scroll_style(root_scroll_style),
    );
    let mut collected = CollectedTree::default();
    if let Some(bar) = super::scroll::scrollbar_for(
        viewport_rect,
        None,
        ScrollAxis::Vertical,
        scroll_offset,
        max_scroll_offset,
        plan.root_content_height,
        env.direction(),
        DEFAULT_SCROLLBAR_WIDTH,
        false,
        viewport_rect,
    ) {
        let bar = bar.with_colors(root_scroll_style.scrollbar_color);
        Arc::make_mut(&mut scene.scrollbars).push(bar);
        collected.root_scrollbars.push(CollectedScrollbar {
            scrollbar: bar,
            transform_id: TransformId::ROOT,
            local_offset: Point::ZERO,
            clip_id: ClipId::ROOT,
            effect_id: EffectId::ROOT,
            world_paint_bounds: intersect_rect(bar.track(), viewport_rect),
        });
    }
    let root_tid = if scroll_offset != 0 {
        Arc::make_mut(&mut scene.property_trees).transforms.push(
            TransformId::ROOT,
            None,
            PaintMatrix::translate(0.0, -(scroll_offset as f32)),
            PaintMatrix::translate(0.0, -(scroll_offset as f32)),
            false,
            true,
            false,
        )
    } else {
        TransformId::ROOT
    };
    // 平移发生在布局之后：内容坐标不变，所有 emitted 几何共享同一偏移。
    let origin = Point::new(0.0, 0.0 - scroll_offset as f32);
    let root = layout.root;
    let stacking = Stacking::new(snapshot, env, layout)?;
    motion.begin(env, &stacking.intrinsic_roots(), layout);
    let mut emitter = Emitter {
        layout,
        motion,
        plan,
        snapshot,
        env,
        paths,
        viewport,
        elements: snapshot
            .elements()
            .map(|element| (element.id(), element))
            .collect(),
        bases,
        viewport_icb_roots: std::collections::HashSet::from([root]),
        target_viewport_icb_roots: std::collections::HashSet::from([root]),
        fixed_icb_tid: TransformId::ROOT,
        fixed_icb_offset: Point::ZERO,
        ghost_fixed_static_shift: None,
        origins: HashMap::new(),
        cb_frames: HashMap::new(),
        active_clip_paths: Vec::new(),
        emit_records: HashMap::with_capacity(est_nodes),
        stacking,
    };
    emitter.emit_node(
        root,
        origin,
        Point::ZERO,
        None,
        viewport_rect,
        root_tid,
        Point::ZERO,
        TargetParentFrame::new(root_tid, Point::ZERO),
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
    // overlay 层在页面内容之后发射：绘制覆盖内容，反向命中先于内容。
    let pending: HashMap<NodeId, PendingOverlay> = emitter
        .stacking
        .take_pending()
        .into_iter()
        .map(|overlay| (overlay.id, overlay))
        .collect();
    let mut overlay_nodes = 0_u64;
    let units = emitter.stacking.take_units();
    for unit in units {
        emitter.emit_unit(
            unit,
            &pending,
            shaper,
            &mut scene,
            &mut collected,
            &mut overlay_nodes,
        )?;
    }
    let emit_records = emitter.emit_records;
    let hidden = emitter.stacking.take_hidden();
    let old_to_new = super::layout_overlay::finalize_full_emit(
        &mut scene,
        &collected,
        hidden,
        overlay_nodes,
        layout,
        motion,
        pre_summary,
        snapshot,
        viewport,
        env,
        shaper,
        palette,
    )?;
    Ok((scene, emit_records, old_to_new))
}

impl Emitter<'_> {
    /// Phase 1 DOM 遍历发射：更新三棵正交属性树与 `Scene::elements`，并返回 [`CollectedTree`] 节点索引。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_node(
        &mut self,
        node: TaffyNodeId,
        origin: Point,
        content_origin: Point,
        parent: Option<NodeId>,
        clip: Rect,
        parent_tid: TransformId,
        parent_local_offset: Point,
        target_parent: TargetParentFrame,
        parent_clip_id: ClipId,
        parent_clip_for_fixed: ClipId,
        parent_effect_id: EffectId,
        parent_is_flex_or_grid: bool,
        is_layer_root: bool,
        is_floated: bool,
        inherited_cursor: Cursor,
        inherited_disabled: bool,
        enter_opacity: f32,
        transform_origin: Option<Point>,
        propagated_decorations: &[PropagatedDecorationSpec],
        shaper: &mut TextShaper,
        scene: &mut Scene,
        collected: &mut CollectedTree,
        layer: SceneLayer,
    ) -> Result<Option<u32>, SceneError> {
        let layout = self.layout.tree.layout(node).map_err(layout_error)?;
        let rect = Rect::new(
            origin.x + layout.location.x,
            origin.y + layout.location.y,
            layout.size.width,
            layout.size.height,
        );
        let content_rect = Rect::new(
            content_origin.x + layout.location.x,
            content_origin.y + layout.location.y,
            layout.size.width,
            layout.size.height,
        );
        let border_origin = Point::new(rect.x, rect.y);
        let content_border_origin = Point::new(content_rect.x, content_rect.y);
        if node == self.layout.root {
            // 合成根不是元素；它的绝对定位子节点仍以它为包含块。
            self.origins.insert(node, (origin, content_origin));
            self.cb_frames.insert(
                node,
                CbFrame {
                    tid: parent_tid,
                    offset: parent_local_offset,
                    clip_id: parent_clip_id,
                    cp_depth: self.active_clip_paths.len(),
                    legacy_clip: clip,
                },
            );
            for child in dom_children(self.layout, node)? {
                if let Some(child_idx) = self.emit_child(
                    child,
                    border_origin,
                    content_border_origin,
                    parent,
                    clip,
                    parent_tid,
                    parent_local_offset,
                    parent_clip_id,
                    parent_clip_for_fixed,
                    parent_effect_id,
                    false,
                    false,
                    inherited_cursor,
                    inherited_disabled,
                    enter_opacity,
                    propagated_decorations,
                    shaper,
                    scene,
                    collected,
                    layer,
                )? {
                    collected.content_roots.push(child_idx);
                }
            }
            return Ok(None);
        }
        let meta = self
            .layout
            .meta
            .get(&node)
            .ok_or_else(|| SceneError::Layout {
                message: String::from("a laid-out node has no retained metadata"),
            })?;
        let id = match meta.kind {
            Kind::Element(id) => id,
            Kind::Pseudo(owner_id, slot) => {
                return emit_pseudo_node(
                    self.layout,
                    self.motion,
                    self.env,
                    node,
                    owner_id,
                    slot,
                    origin,
                    content_origin,
                    clip,
                    parent_tid,
                    parent_local_offset,
                    target_parent,
                    parent_clip_id,
                    parent_effect_id,
                    parent_is_flex_or_grid,
                    is_floated,
                    inherited_disabled,
                    propagated_decorations,
                    shaper,
                    scene,
                    collected,
                    layer,
                );
            }
            Kind::Text => return Ok(None),
        };
        if meta
            .style
            .as_ref()
            .is_some_and(|s| s.display == taffy::prelude::Display::None)
        {
            return Ok(None);
        }
        let element = self
            .elements
            .get(&id)
            .copied()
            .ok_or_else(|| SceneError::Layout {
                message: String::from("the snapshot lost a laid-out element"),
            })?;
        let mut resolved = meta.resolved.ok_or_else(|| SceneError::Layout {
            message: String::from("a laid-out element has no resolved style"),
        })?;
        let target_style = meta.target_resolved.unwrap_or(resolved);
        let icon_shape = meta.icon.clone();
        let declared_cursor = meta.cursor;
        let cursor_control = meta.cursor_control;
        let slide = meta.slide;
        let cascade_transform = meta.cascade_transform.clone();
        let target_cascade_transform = meta.target_cascade_transform.clone();
        let paint_visuals = meta.paint_visuals.clone();
        let target_paint_visuals = meta.target_paint_visuals.clone();
        let local_rect = Rect::new(0.0, 0.0, layout.size.width, layout.size.height);
        let local_ref_box = super::paint_visuals::transform_reference_box(
            local_rect,
            layout,
            paint_visuals.as_deref(),
        );
        let local_origin = transform_origin.unwrap_or_else(|| {
            super::paint_visuals::compute_transform_origin(local_ref_box, paint_visuals.as_deref())
        });
        let mut own_local = SampledTransform::from_pair(resolved.transform(), cascade_transform)
            .to_matrix(local_ref_box, local_origin);
        let target_box = self.layout.target_layout_rects.get(&node).copied();
        let target_rect = target_box.map(|tb| tb.rect);
        let target_local_rect =
            target_rect.map_or(local_rect, |r| Rect::new(0.0, 0.0, r.width, r.height));
        let target_ref_box = super::paint_visuals::transform_reference_box_with_insets(
            target_local_rect,
            target_box.map_or(layout.border, |tb| tb.border),
            target_box.map_or(layout.padding, |tb| tb.padding),
            target_paint_visuals.as_deref(),
        );
        let target_local_origin = transform_origin.unwrap_or_else(|| {
            super::paint_visuals::compute_transform_origin(
                target_ref_box,
                target_paint_visuals.as_deref(),
            )
        });
        let target_own_local =
            SampledTransform::from_pair(target_style.transform(), target_cascade_transform)
                .to_matrix(target_ref_box, target_local_origin);
        if let Some(side) = slide {
            let offset = side.offset(local_rect, resolved.direction());
            self.motion.record_slide(id, offset);
            if enter_opacity < 1.0 {
                let reveal = 1.0 - enter_opacity;
                own_local =
                    PaintMatrix::translate(offset.x * reveal, offset.y * reveal).then(own_local);
            }
        }
        if is_layer_root && enter_opacity < 1.0 {
            resolved = resolved.with_opacity(resolved.opacity() * enter_opacity);
        }
        let has_declared_transform =
            resolved.has_declared_transform() || target_style.has_declared_transform();
        let pos_in_parent = Point::new(
            parent_local_offset.x + layout.location.x,
            parent_local_offset.y + layout.location.y,
        );
        let t_loc = target_rect.map_or(Point::new(layout.location.x, layout.location.y), |r| {
            Point::new(r.x, r.y)
        });
        let target_pos_in_parent = Point::new(
            target_parent.offset.x + t_loc.x,
            target_parent.offset.y + t_loc.y,
        );
        let (self_tid, self_local_offset) = if !own_local.is_identity()
            || !target_own_local.is_identity()
            || target_parent.tid != parent_tid
            || target_pos_in_parent != pos_in_parent
            || has_declared_transform
            || slide.is_some()
        {
            let shift = PaintMatrix::translate(pos_in_parent.x, pos_in_parent.y);
            let target_shift =
                PaintMatrix::translate(target_pos_in_parent.x, target_pos_in_parent.y);
            let pt = Arc::make_mut(&mut scene.property_trees);
            let tid = pt.transforms.push_with_target_parent(
                parent_tid,
                target_parent.tid,
                Some(id),
                shift.then(own_local),
                target_shift.then(target_own_local),
                has_declared_transform,
                false,
                slide.is_some(),
            );
            (tid, Point::ZERO)
        } else {
            (parent_tid, pos_in_parent)
        };

        let own_clip_path =
            resolve_element_clip_path(local_rect, layout, resolved, paint_visuals.as_deref());
        let is_positioned = meta
            .style
            .as_ref()
            .is_some_and(|s| s.position != taffy::prelude::Position::Static);
        let z_index = resolved.z_index();
        let (self_effect_id, creates_stacking_context) = super::property_tree::push_element_effect(
            &mut scene.property_trees,
            parent_effect_id,
            EffectGroupKey::Element(PaintKey::Node(id)),
            self_tid,
            self_local_offset,
            parent_clip_id,
            local_rect,
            layout,
            resolved,
            paint_visuals.as_deref(),
            own_clip_path.clone(),
            has_declared_transform,
            is_layer_root,
            is_positioned,
            parent_is_flex_or_grid,
        );
        let (self_clip_id, self_clip_for_fixed, pushed_clip_path) = if let Some(cp) = own_clip_path
        {
            let pt = Arc::make_mut(&mut scene.property_trees);
            let cid = pt.clips.push(
                &pt.transforms,
                parent_clip_id,
                self_tid,
                self_local_offset,
                ClipShape::ClipPath(Arc::clone(&cp)),
                true,
                Some(self_effect_id),
            );
            let fixed_cid = pt.clips.push(
                &pt.transforms,
                parent_clip_for_fixed,
                self_tid,
                self_local_offset,
                ClipShape::ClipPath(Arc::clone(&cp)),
                true,
                Some(self_effect_id),
            );
            self.active_clip_paths
                .push((self_effect_id, self_tid, self_local_offset, cp));
            (cid, fixed_cid, true)
        } else {
            (parent_clip_id, parent_clip_for_fixed, false)
        };
        let child_content_clip = {
            let mut cid = self_clip_id;
            let both_axes_clipped =
                resolved.effective_overflow_x().clips() && resolved.effective_overflow_y().clips();
            // intrinsic `<overlay>` 根自身的祖先裁剪是视口（`ClipId::ROOT`），避免预变换矩形截断
            // 变换后的浮层本体、阴影或滚动条；其子树仍在本浮层的变换坐标系下按自身边界裁剪。
            if is_layer_root && meta.intrinsic == Some(Intrinsic::Overlay) && !both_axes_clipped {
                let is_identity_viewport = self_tid == TransformId::ROOT
                    && self_local_offset == Point::ZERO
                    && local_rect
                        == Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
                if !is_identity_viewport {
                    let pt = Arc::make_mut(&mut scene.property_trees);
                    cid = pt.clips.push(
                        &pt.transforms,
                        cid,
                        self_tid,
                        self_local_offset,
                        ClipShape::Rect(local_rect),
                        false,
                        None,
                    );
                }
            }
            if let Some((outer_shape, pad_shape)) =
                overflow_clip_shape(local_rect, layout, resolved, paint_visuals.as_deref())
            {
                let pt = Arc::make_mut(&mut scene.property_trees);
                for shape in outer_shape.into_iter().chain(std::iter::once(pad_shape)) {
                    cid = pt.clips.push(
                        &pt.transforms,
                        cid,
                        self_tid,
                        self_local_offset,
                        shape,
                        false,
                        None,
                    );
                }
            }
            cid
        };
        let container = self.plan.container(node);
        let own_offset = container.map_or(ScrollOffset::ZERO, |plan| plan.offset);
        let (child_base_tid, child_base_offset) = if own_offset != ScrollOffset::ZERO {
            let shift = PaintMatrix::translate(
                self_local_offset.x - own_offset.x() as f32,
                self_local_offset.y - own_offset.y() as f32,
            );
            let scroll_tid = Arc::make_mut(&mut scene.property_trees).transforms.push(
                self_tid,
                Some(id),
                shift,
                shift,
                false,
                true,
                false,
            );
            (scroll_tid, Point::ZERO)
        } else {
            (self_tid, self_local_offset)
        };
        let content_scene_origin = Point::new(
            border_origin.x - own_offset.x() as f32,
            border_origin.y - own_offset.y() as f32,
        );
        let content_clip = content_clip(rect, layout, resolved, paint_visuals.as_deref(), clip);
        self.origins
            .insert(node, (content_scene_origin, content_border_origin));
        self.cb_frames.insert(
            node,
            CbFrame {
                tid: child_base_tid,
                offset: child_base_offset,
                clip_id: child_content_clip,
                cp_depth: self.active_clip_paths.len(),
                legacy_clip: content_clip,
            },
        );

        let world_transform = scene
            .property_trees
            .transforms
            .world_with_offset(self_tid, self_local_offset);
        let inv_world_transform = world_transform.inverse();
        let target_world = scene
            .property_trees
            .transforms
            .target_world_with_offset(self_tid, self_local_offset);
        let visual_bounds = world_transform.map_rect(local_rect);
        let target_visual_bounds = target_world.map_rect(target_local_rect);
        let self_clip_node = scene.property_trees.clips.get(self_clip_id).clone();
        let uia_bounds = intersect_rect(visual_bounds, self_clip_node.overflow_world_aabb);
        let clip_aabb = self_clip_node.world_aabb;
        let clip_empty = self_clip_node.is_empty;
        let has_filter_outset = scene
            .property_trees
            .effects
            .has_ancestor_filter_outset(self_effect_id);
        let paint_clip_empty = if has_filter_outset {
            scene.property_trees.clips.get(ClipId::ROOT).is_empty
        } else {
            clip_empty
        };

        let css_visible = resolved.is_css_visible();
        let out_of_flow = meta.style.as_ref().is_some_and(|s| {
            matches!(
                s.position,
                taffy::prelude::Position::Absolute | taffy::prelude::Position::Fixed
            )
        });
        let active_propagated = if out_of_flow
            || paint_visuals
                .as_deref()
                .is_some_and(|v| v.text_decoration_stop)
        {
            &[][..]
        } else {
            propagated_decorations
        };
        let children = self
            .layout
            .tree
            .children_slice(node)
            .map_err(layout_error)?;
        let mut local_runs = LocalRuns::Empty;
        let mut local_decorations: Vec<(DecorationKind, Rect)> = Vec::new();
        let mut local_propagated: Vec<PropagatedDecorationDraw> = Vec::new();
        let mut local_foreground_hit_rects: Vec<Rect> = Vec::new();
        let access_key = self
            .env
            .access_keys_visible()
            .then(|| element.access_key())
            .flatten();
        let mut access_key_underlined = false;
        if css_visible
            && !paint_clip_empty
            && (has_filter_outset || !scene.property_trees.clips.get(child_content_clip).is_empty)
        {
            for child in children {
                if self.layout.meta.get(child).map(|meta| meta.kind) != Some(Kind::Text) {
                    continue;
                }
                let child_layout = self.layout.tree.layout(*child).map_err(layout_error)?;
                let child_local = Rect::new(
                    child_layout.location.x - own_offset.x() as f32,
                    child_layout.location.y - own_offset.y() as f32,
                    child_layout.size.width,
                    child_layout.size.height,
                );
                let context = self.layout.tree.get_node_context(*child).ok_or_else(|| {
                    SceneError::Layout {
                        message: String::from("a text leaf has no content"),
                    }
                })?;
                let child_vis_local = expand_for_text_overflow_effects(
                    child_local,
                    paint_visuals.as_deref(),
                    active_propagated,
                    context.style,
                    false,
                );
                if !scene.property_trees.rect_paint_visible(
                    world_transform.map_rect(child_vis_local),
                    child_content_clip,
                    self_effect_id,
                ) {
                    continue;
                }
                local_foreground_hit_rects.push(child_local);
                let shaped = shaper.shape(&context.text, child_local.width, context.style);
                let text_origin = Point::new(child_local.x, child_local.y);
                local_runs.push_arc(crate::text::runs_arc(
                    &shaped,
                    text_origin,
                    context.style.font_smoothing,
                ));
                local_decorations.extend(text_decorations(
                    context.style,
                    paint_visuals.as_deref(),
                    &shaped,
                    text_origin,
                ));
                local_propagated.extend(materialize_propagated_decorations(
                    active_propagated,
                    context.style.size,
                    &shaped,
                    text_origin,
                ));
                if !access_key_underlined
                    && let Some(declared) = access_key
                    && let Some(index) = context
                        .text
                        .chars()
                        .position(|candidate| access_key_matches(declared, candidate))
                {
                    let before = local_decorations.len();
                    for r in shaped.selection(text_origin, CharRange::new(index, index + 1)) {
                        local_decorations.push((
                            DecorationKind::AccessKey,
                            Rect::new(r.x, r.bottom() - 1.0, r.width, 1.0),
                        ));
                    }
                    access_key_underlined = local_decorations.len() > before;
                }
            }
        }

        let intrinsic =
            Intrinsic::from_tag(element.tag()).ok_or_else(|| SceneError::UnsupportedTag {
                node: id,
                tag: element.tag(),
            })?;
        let focused = self.snapshot.focus() == Some(id);
        let read_only = element.read_only();
        let multiline_input = element.multiline();
        let mut logical_caret = None;
        let mut paint_caret = None;
        let mut paint_caret_clamp_x = None;
        let mut caret_stops: Option<Vec<CaretStop>> = None;
        let mut char_spans: Option<Vec<CharSpan>> = None;
        let mut word_ranges = None;
        let mut paragraph_ranges = None;
        let mut caret_value_len = 0usize;
        let mut is_placeholder_text = false;
        if intrinsic == Intrinsic::TextInput && css_visible && !paint_clip_empty {
            let display = display_text(element);
            let input_text_style =
                effective_input_text_style(display.placeholder, resolved, paint_visuals.as_deref());
            let ph_override = display
                .placeholder
                .then(|| {
                    paint_visuals
                        .as_deref()
                        .and_then(|v| v.placeholder_visual.as_ref())
                })
                .flatten();
            let input_propagated = if ph_override.is_some_and(|ph| {
                ph.text_decoration_line == Some(zenui_style::cascade::TextDecorationLineFlags::NONE)
            }) {
                &[][..]
            } else {
                active_propagated
            };
            let input_vis_local = expand_for_text_overflow_effects(
                local_rect,
                paint_visuals.as_deref(),
                input_propagated,
                input_text_style,
                display.placeholder,
            );
            if scene.property_trees.rect_paint_visible(
                world_transform.map_rect(input_vis_local),
                self_clip_id,
                self_effect_id,
            ) {
                let content_box_local_rect = content_box_rect(local_rect, layout);
                local_foreground_hit_rects.push(content_box_local_rect);
                let (local_content, width) = content_box(local_rect, layout);
                let text_origin = Point::new(
                    local_content.x - own_offset.x() as f32,
                    local_content.y - own_offset.y() as f32,
                );
                is_placeholder_text = display.placeholder;
                let shaped = shaper.shape(&display.text, width, input_text_style);
                let view = EditView {
                    element,
                    preedit: display.preedit,
                    composition: display.composition,
                    placeholder: display.placeholder,
                    shaped,
                    origin: text_origin,
                };
                local_runs.push_arc(crate::text::runs_arc(
                    &view.shaped,
                    view.origin,
                    input_text_style.font_smoothing,
                ));
                local_decorations.extend(placeholder_text_decorations(
                    input_text_style,
                    paint_visuals.as_deref(),
                    ph_override,
                    &view.shaped,
                    view.origin,
                ));
                local_propagated.extend(materialize_propagated_decorations(
                    input_propagated,
                    input_text_style.size,
                    &view.shaped,
                    view.origin,
                ));
                add_edit_decorations(
                    view.element,
                    view.preedit,
                    view.placeholder,
                    &view.shaped,
                    view.origin,
                    content_box_local_rect,
                    focused,
                    self.env.window_active(),
                    inherited_disabled || element.disabled(),
                    read_only,
                    self.env.caret_width(),
                    &mut local_decorations,
                    &mut logical_caret,
                    &mut paint_caret,
                    &mut paint_caret_clamp_x,
                );
                let visible_source = view.shaped.visible_chars();
                let mut crlf_interior: Vec<bool> = Vec::new();
                if !view.placeholder {
                    let mut prev_cr = false;
                    crlf_interior.reserve(visible_source + 1);
                    for ch in display.text.chars().take(visible_source + 1) {
                        crlf_interior.push(prev_cr && ch == '\n');
                        prev_cr = ch == '\r';
                    }
                }
                caret_stops = Some(
                    view.shaped
                        .caret_stops_with_lines(view.origin)
                        .into_iter()
                        .filter(|stop| {
                            if view.placeholder {
                                stop.source_index == 0
                            } else {
                                stop.source_index <= visible_source
                                    && !crlf_interior
                                        .get(stop.source_index)
                                        .copied()
                                        .unwrap_or(false)
                            }
                        })
                        .map(|stop| CaretStop {
                            value_index: if view.placeholder {
                                0
                            } else {
                                value_index(stop.source_index, view.preedit, view.composition)
                            },
                            caret: stop.caret,
                            line_top: stop.line_top,
                            line_bottom: stop.line_bottom,
                        })
                        .collect(),
                );
                if !view.placeholder {
                    let value_text = element.text_value().unwrap_or_default();
                    let value_chars = value_text.chars().count();
                    caret_value_len = value_chars;
                    let visible_max = value_index(visible_source, view.preedit, view.composition)
                        .min(value_chars);
                    let spans: Vec<CharSpan> = view
                        .shaped
                        .visual_char_spans(view.origin)
                        .into_iter()
                        .filter_map(|span| {
                            let idx =
                                value_index(span.source_index, view.preedit, view.composition);
                            (idx < visible_max).then_some(CharSpan {
                                line_top: span.line_top,
                                line_bottom: span.line_bottom,
                                x0: span.x0,
                                x1: span.x1,
                                value_index: idx,
                            })
                        })
                        .collect();
                    if !spans.is_empty() {
                        char_spans = Some(spans);
                    }
                    let mut ranges: Vec<(usize, usize)> = view
                        .shaped
                        .word_ranges()
                        .into_iter()
                        .map(|(start, end)| {
                            (
                                value_index(start, view.preedit, view.composition).min(visible_max),
                                value_index(end, view.preedit, view.composition).min(visible_max),
                            )
                        })
                        .filter(|(start, end)| start < end)
                        .collect();
                    ranges.sort_unstable();
                    ranges.dedup();
                    word_ranges = Some(ranges.into_boxed_slice());

                    if visible_max > 0 {
                        let paragraphs: Vec<(usize, usize)> = view
                            .shaped
                            .paragraph_ranges()
                            .into_iter()
                            .map(|(start, end)| {
                                let mapped_start =
                                    value_index(start, view.preedit, view.composition)
                                        .min(visible_max);
                                let mapped_end = value_index(end, view.preedit, view.composition)
                                    .min(visible_max);
                                (mapped_start.min(mapped_end), mapped_end)
                            })
                            .collect();
                        if !paragraphs.is_empty() {
                            paragraph_ranges = Some(paragraphs.into_boxed_slice());
                        }
                    }
                }
            }
        }

        let visual = visual(intrinsic, element);
        let stroke_width_explicit = meta
            .written_explicit
            .contains(zenui_style::cascade::StandardProperty::StrokeWidth);
        let own_transform_identity = own_local.is_identity();
        let transform_origin_default_center = paint_visuals
            .as_deref()
            .is_none_or(|v| v.transform_origin.is_none());
        let animated_scale = own_local != target_own_local || target_parent.tid != parent_tid;
        let local_icon = css_visible.then_some(icon_shape).flatten().map(|entry| {
            IconElement::new(
                entry.glyph,
                content_box_rect(local_rect, layout),
                resolved.icon_stroke(),
                stroke_width_explicit,
                entry.mirror_opt_out,
            )
            .with_transform_context(
                own_transform_identity,
                transform_origin_default_center,
                animated_scale,
            )
        });
        let scene_icon = local_icon
            .as_ref()
            .map(|icon| icon.clone().translated(border_origin));
        let local_image = css_visible
            .then_some(meta.image.as_ref())
            .flatten()
            .map(|content| {
                ImageElement::new(
                    content,
                    content_box_rect(local_rect, layout),
                    resolved.object_fit(),
                    resolved.image_align_x(),
                    resolved.image_align_y(),
                    resolved.direction(),
                )
            });
        let scene_image = local_image
            .as_ref()
            .map(|image| image.clone().translated(border_origin));
        let checkbox_native_indicator = matches!(visual, super::Visual::Checkbox { checked: true })
            && element.child_count() == 0;
        if local_icon.is_some() || local_image.is_some() {
            local_foreground_hit_rects.push(content_box_rect(local_rect, layout));
        } else if checkbox_native_indicator {
            local_foreground_hit_rects.push(local_rect);
        }
        let hovered = hovered_self(self.env, self.paths, id);
        let pointer_pressed = pressed_self(self.env, self.paths, id);
        let effective_disabled = inherited_disabled || element.disabled();
        let cursor_disabled = effective_disabled || element.aria_disabled();
        let mut cursor = declared_cursor.unwrap_or(inherited_cursor);
        if cursor_disabled && (cursor_control || inherited_cursor == Cursor::NotAllowed) {
            cursor = Cursor::NotAllowed;
        }
        let local_runs = local_runs.into_arc();
        let has_scene_decorations = !local_propagated.is_empty()
            || !local_decorations.is_empty()
            || logical_caret.is_some();
        if has_scene_decorations {
            let decs = Arc::make_mut(&mut scene.decorations);
            for draw in &local_propagated {
                decs.push(Decoration {
                    node: id,
                    kind: draw.kind,
                    rect: world_transform.map_rect(draw.rect),
                });
            }
            for (kind, decoration) in &local_decorations {
                decs.push(Decoration {
                    node: id,
                    kind: *kind,
                    rect: world_transform.map_rect(*decoration),
                });
            }
            if let Some(c) = logical_caret {
                decs.push(Decoration {
                    node: id,
                    kind: DecorationKind::Caret,
                    rect: world_transform.map_rect(c),
                });
            }
        }
        let outline_extent = if resolved.outline_width() > 0.0 {
            (resolved.outline_offset() + resolved.outline_width()).max(0.0)
        } else {
            0.0
        };
        let (local_ink_bounds, local_bounds) = paint_bounds(
            local_rect,
            &local_runs,
            &local_decorations,
            &local_propagated,
            paint_caret,
            local_icon.as_ref(),
            outline_extent,
            resolved,
            paint_visuals.as_deref(),
            is_placeholder_text,
        );
        let paint_bounds_world = world_transform.map_rect(local_bounds);
        let ink_world = world_transform.map_rect(local_ink_bounds);
        let world_paint_bounds = compute_world_paint_bounds(
            &scene.property_trees.transforms,
            &scene.property_trees.clips,
            self_tid,
            self_local_offset,
            self_clip_id,
            local_bounds,
        );
        let own_prop_spec = spec_for_element(
            resolved,
            paint_visuals.as_deref(),
            element.disabled(),
            matches!(visual, super::Visual::Button { pressed: true }),
            shaper,
        );
        let hit_visible = css_visible && !clip_empty && overlaps_clip(visual_bounds, clip_aabb);
        let paint_visible = hit_visible
            || (css_visible
                && !paint_clip_empty
                && scene.property_trees.rect_paint_visible(
                    ink_world,
                    self_clip_id,
                    self_effect_id,
                ));
        let has_foreground = !local_runs.is_empty()
            || !local_decorations.is_empty()
            || !local_propagated.is_empty()
            || paint_caret.is_some()
            || local_icon.is_some()
            || local_image.is_some()
            || resolved.outline_width() > 0.0
            || checkbox_native_indicator;
        let content_box_local = content_box_rect(local_rect, layout);
        let padding_arr = [
            layout.padding.top,
            layout.padding.right,
            layout.padding.bottom,
            layout.padding.left,
        ];
        let computed = meta
            .computed
            .clone()
            .or_else(|| {
                self.layout
                    .cascade
                    .cached(element.key())
                    .map(|c| Arc::clone(&c.style))
            })
            .unwrap_or_else(|| Arc::new(zenui_style::cascade::ComputedStyle::default()));
        let selection_paint = if !focused {
            super::paint_record::SelectionPaintMode::Hidden
        } else if self.env.window_active() {
            super::paint_record::SelectionPaintMode::Active
        } else {
            super::paint_record::SelectionPaintMode::InactiveWindow
        };
        let paint_element = paint_visible.then(|| {
            Arc::new(PaintElement {
                paint_key: PaintKey::Node(id),
                id,
                rect: local_rect,
                bounds: local_bounds,
                visual,
                resolved,
                paint_visuals: paint_visuals.clone(),
                padding: padding_arr,
                disabled: element.disabled(),
                hovered,
                pointer_pressed,
                is_placeholder_text,
                selection_paint,
                decorations: local_decorations,
                propagated_decorations: local_propagated,
                text: Arc::clone(&local_runs),
                caret: paint_caret,
                caret_clamp_x: paint_caret_clamp_x,
                icon: local_icon,
                image: local_image,
                foreground_hit_rects: local_foreground_hit_rects,
                window_frame_overlay: false,
                checkbox_native_indicator,
            })
        });
        let has_filter_op = paint_element.as_deref().is_some_and(element_has_filter_op);
        let scene_element_idx = scene.elements.len();
        Arc::make_mut(&mut scene.node_index).insert(id, scene_element_idx as u32);
        let css_content_rect = Rect::new(
            rect.x + content_box_local.x,
            rect.y + content_box_local.y,
            content_box_local.width,
            content_box_local.height,
        );
        Arc::make_mut(&mut scene.elements).push(SceneElement {
            id,
            parent,
            tag: element.tag(),
            rect,
            clip,
            content_rect,
            css_content_rect,
            visual,
            computed,
            resolved,
            layer,
            disabled: element.disabled(),
            hovered,
            pointer_pressed,
            focused,
            cursor,
            local_text: local_runs,
            text_origin: border_origin,
            translated_text: OnceLock::new(),
            caret_stops: caret_stops.map(Arc::from),
            char_spans: char_spans.map(Arc::from),
            word_ranges: word_ranges.map(Arc::from),
            paragraph_ranges: paragraph_ranges.map(Arc::from),
            caret_value_len,
            multiline_input,
            placement: None,
            overlay_ghost_state: None,
            hit_transparent: meta.hit_transparent
                || resolved.pointer_events() == PointerEventsVal::None,
            icon: scene_icon.map(Arc::new),
            image: scene_image.map(Arc::new),
            paint_bounds: paint_bounds_world,
            clip_id: self_clip_id,
            content_clip_id: child_content_clip,
            effect_id: self_effect_id,
            world_transform,
            inv_world_transform,
            target_world_transform: target_world,
            visual_bounds,
            uia_bounds,
            target_visual_bounds,
            target_local_size: (target_local_rect.width, target_local_rect.height),
            scroll_style: paint_visuals.as_deref().and_then(|v| v.scroll.clone()),
        });
        let has_pseudos = self
            .layout
            .pseudo_nodes
            .contains_key(&(node, super::PseudoSlot::Before))
            || self
                .layout
                .pseudo_nodes
                .contains_key(&(node, super::PseudoSlot::After));
        self.emit_records.insert(
            node,
            super::incremental::NodeEmitRecord::new(
                id,
                scene_element_idx,
                self_tid,
                self_local_offset,
                (self_tid != parent_tid && self_local_offset == Point::ZERO).then_some(self_tid),
                pos_in_parent,
                local_ref_box,
                self_clip_id,
                child_content_clip,
                self_effect_id,
                creates_stacking_context.then_some(self_effect_id),
                local_rect,
                border_origin,
                content_box_local,
                padding_arr,
                paint_clip_empty,
                clip_empty,
                clip_aabb,
                has_filter_op,
                has_foreground,
                !meta.child_keys.is_empty(),
                has_pseudos,
                has_scene_decorations,
                intrinsic == Intrinsic::TextInput,
                inherited_cursor,
                inherited_disabled,
                cursor_control,
                own_prop_spec.clone(),
                meta.cascade_transform.clone(),
                target_style.transform(),
                meta.target_cascade_transform.clone(),
                target_own_local,
                target_parent.tid != parent_tid,
                target_paint_visuals,
                paint_visuals,
            ),
        );
        emit_scroll_container(
            self.viewport,
            scene,
            id,
            rect,
            layout,
            clip,
            container,
            resolved.direction(),
            css_visible,
            layer,
        );
        let collected_scrollbars: Vec<CollectedScrollbar> = if !paint_clip_empty {
            local_scrollbars_for(
                id,
                local_rect,
                layout,
                container,
                resolved.direction(),
                css_visible,
            )
            .into_iter()
            .filter_map(|bar| {
                let bar_wb = compute_world_paint_bounds(
                    &scene.property_trees.transforms,
                    &scene.property_trees.clips,
                    self_tid,
                    self_local_offset,
                    self_clip_id,
                    bar.track(),
                );
                let visible = (bar_wb.width > 0.0 && bar_wb.height > 0.0)
                    || (has_filter_outset
                        && scene.property_trees.rect_paint_visible(
                            world_transform.map_rect(bar.track()),
                            self_clip_id,
                            self_effect_id,
                        ));
                visible.then_some(CollectedScrollbar {
                    scrollbar: bar,
                    transform_id: self_tid,
                    local_offset: self_local_offset,
                    clip_id: self_clip_id,
                    effect_id: self_effect_id,
                    world_paint_bounds: bar_wb,
                })
            })
            .collect()
        } else {
            Vec::new()
        };

        let tree_order = collected.alloc_order();
        let node_idx = collected.push_node(CollectedNode {
            paint_key: PaintKey::Node(id),
            owner_id: id,
            scene_element_idx: Some(scene_element_idx),
            hit_visible,
            paint_element,
            has_filter_op,
            transform_id: self_tid,
            local_offset: self_local_offset,
            self_clip_id,
            effect_id: self_effect_id,
            owns_effect: creates_stacking_context,
            creates_stacking_context,
            is_positioned,
            is_floated,
            z_index,
            tree_order,
            scrollbars: collected_scrollbars,
            children: Vec::new(),
            world_paint_bounds,
        });

        let mut child_prop_buf = Vec::new();
        let child_propagated = if let Some(spec) = own_prop_spec {
            child_prop_buf.reserve(active_propagated.len() + 1);
            child_prop_buf.extend_from_slice(active_propagated);
            child_prop_buf.push(spec);
            &child_prop_buf[..]
        } else {
            active_propagated
        };
        let parent_is_block = meta.style.as_ref().is_some_and(|s| {
            matches!(
                s.display,
                taffy::prelude::Display::Block | taffy::prelude::Display::FlowRoot
            )
        });
        let is_flex_or_grid = meta.style.as_ref().is_some_and(|s| {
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
        let mut child_indices = Vec::new();
        for child in dom_children(self.layout, node)? {
            let child_floated = parent_is_block
                && self
                    .layout
                    .meta
                    .get(&child)
                    .and_then(|m| m.style.as_ref())
                    .is_some_and(|s| !s.position.is_out_of_flow() && s.float != taffy::Float::None);
            let child_prop = if child_floated {
                &[][..]
            } else {
                child_propagated
            };
            if let Some(child_idx) = self.emit_child(
                child,
                content_scene_origin,
                content_border_origin,
                Some(id),
                content_clip,
                child_base_tid,
                child_base_offset,
                child_content_clip,
                self_clip_for_fixed,
                self_effect_id,
                is_flex_or_grid,
                child_floated,
                cursor,
                effective_disabled,
                enter_opacity,
                child_prop,
                shaper,
                scene,
                collected,
                layer,
            )? {
                child_indices.push(child_idx);
            }
        }
        collected.nodes[node_idx as usize].children = child_indices;
        if pushed_clip_path {
            self.active_clip_paths.pop();
        }
        Ok(Some(node_idx))
    }

    /// 发射一个子节点；页面内容层里的 overlay 根被推迟到 overlay 层。
    #[allow(clippy::too_many_arguments)]
    fn emit_child(
        &mut self,
        child: TaffyNodeId,
        parent_origin: Point,
        parent_content_origin: Point,
        parent: Option<NodeId>,
        clip: Rect,
        parent_tid: TransformId,
        parent_local_offset: Point,
        parent_clip_id: ClipId,
        parent_clip_for_fixed: ClipId,
        parent_effect_id: EffectId,
        parent_is_flex_or_grid: bool,
        is_floated: bool,
        inherited_cursor: Cursor,
        inherited_disabled: bool,
        enter_opacity: f32,
        propagated_decorations: &[PropagatedDecorationSpec],
        shaper: &mut TextShaper,
        scene: &mut Scene,
        collected: &mut CollectedTree,
        layer: SceneLayer,
    ) -> Result<Option<u32>, SceneError> {
        let viewport_fixed = self.is_viewport_fixed(child);
        let (
            origin,
            content_origin,
            clip,
            child_tid,
            child_offset,
            child_clip_id,
            child_fixed_clip,
        ) = if viewport_fixed {
            let vp = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
            let off = self.fixed_icb_offset_for(child, false);
            (
                off,
                off,
                vp,
                self.fixed_icb_tid,
                off,
                parent_clip_for_fixed,
                parent_clip_for_fixed,
            )
        } else if let Some(&base) = self.bases.get(&child) {
            let (origin, content_origin) = self.origins.get(&base).copied().ok_or_else(|| {
                SceneError::Layout {
                    message: String::from(
                        "an absolutely positioned node was laid out before its containing block",
                    ),
                }
            })?;
            let frame = self
                .cb_frames
                .get(&base)
                .copied()
                .ok_or_else(|| SceneError::Layout {
                    message: String::from(
                        "an absolutely positioned node has no containing-block frame",
                    ),
                })?;
            let mut eff_clip = frame.clip_id;
            if self.active_clip_paths.len() > frame.cp_depth {
                let pt = Arc::make_mut(&mut scene.property_trees);
                for (eff_id, cp_tid, cp_off, cp) in &self.active_clip_paths[frame.cp_depth..] {
                    eff_clip = pt.clips.push(
                        &pt.transforms,
                        eff_clip,
                        *cp_tid,
                        *cp_off,
                        ClipShape::ClipPath(Arc::clone(cp)),
                        true,
                        Some(*eff_id),
                    );
                }
            }
            (
                origin,
                content_origin,
                frame.legacy_clip,
                frame.tid,
                frame.offset,
                eff_clip,
                parent_clip_for_fixed,
            )
        } else {
            (
                parent_origin,
                parent_content_origin,
                clip,
                parent_tid,
                parent_local_offset,
                parent_clip_id,
                parent_clip_for_fixed,
            )
        };
        let target_parent = self.resolve_target_parent_frame(
            child,
            parent_tid,
            parent_local_offset,
            child_tid,
            child_offset,
        );
        if layer == SceneLayer::Content
            && let Some(id) = self.overlay_root_id(child)
        {
            self.stacking.defer(
                child,
                origin,
                content_origin,
                id,
                child_tid,
                child_offset,
                target_parent,
                child_clip_id,
                child_fixed_clip,
                self.active_clip_paths.clone(),
                clip,
            );
            return Ok(None);
        }
        self.emit_node(
            child,
            origin,
            content_origin,
            parent,
            clip,
            child_tid,
            child_offset,
            target_parent,
            child_clip_id,
            child_fixed_clip,
            parent_effect_id,
            parent_is_flex_or_grid,
            false,
            is_floated,
            inherited_cursor,
            inherited_disabled,
            enter_opacity,
            None,
            propagated_decorations,
            shaper,
            scene,
            collected,
            layer,
        )
    }

    /// 子节点若是环境标记的 overlay 根，返回它的 Node ID。
    fn overlay_root_id(&self, node: TaffyNodeId) -> Option<NodeId> {
        let meta = self.layout.meta.get(&node)?;
        let Kind::Element(id) = meta.kind else {
            return None;
        };
        self.stacking.is_overlay_root(id).then_some(id)
    }
}

/// 元素是否可能落在裁剪内；零面积元素仍保留，和视口剔除的谓词一致。
///
/// 退化元素可能携带溢出的 glyph run，因此不能仅因自身面积为零就丢弃。
pub(super) fn overlaps_clip(rect: Rect, clip: Rect) -> bool {
    clip.width > 0.0
        && clip.height > 0.0
        && rect.x < clip.right()
        && rect.right() > clip.x
        && rect.y < clip.bottom()
        && rect.bottom() > clip.y
}

/// 两个矩形的交集；没有正面积交集时返回零面积矩形。
pub(super) fn intersect_rect(left: Rect, right: Rect) -> Rect {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let width = (left.right().min(right.right()) - x).max(0.0);
    let height = (left.bottom().min(right.bottom()) - y).max(0.0);
    Rect::new(x, y, width, height)
}
