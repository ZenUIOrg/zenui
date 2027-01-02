//! S07 增量发射引擎、写时复制补丁清单、2D 空间网格与无障碍代际判定。
//!
//! 严格作为优化层工作在 `RetainedLayout` 与全量 `emit()` 之间：
//! - **Tier 1A（叶子/容器纯绘制补丁）**：布局、层叠、变换、裁剪与滚动均未变化时，
//!   仅重建受影响的 `K` 个元素及其分页 `DisplayList` 槽位，完全跳过 `hoisted_bases`、
//!   `scroll::plan`、`Stacking::new` 与全树发射；
//! - **Tier 1B（同结构不透明度补丁）**：已有 `EffectNode` 在 `(0, 1)` 开区间内连续
//!   变化 `opacity` 时，就地更新效果节点并登记整段 `EffectSpan` 为脏；
//! - 任何越出安全前提的变更立即返回 `None`，无缝回退至全量 `emit()`，确保增量路径
//!   与全量路径在场景结构、命中、无障碍与像素上完全等价。

use std::collections::HashMap;
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{NodeId, PresentationDelta, PresentationSnapshot};
use zenui_style::cascade::PointerEventsVal;
use zenui_style::{Cursor, Direction, Overflow};

use crate::SceneError;
use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::{Point, Rect, Viewport};
use crate::palette::RenderPalette;
use crate::text::TextShaper;

use super::clip_path::{
    compute_world_paint_bounds, compute_world_paint_bounds_with_matrix, resolve_element_clip_path,
};
use super::interaction::{
    InteractionPaths, SceneEnv, effective_hovered, effective_pressed, hovered_self, pressed_self,
};
use super::layout::overlaps_clip;
use super::motion::{CascadeTransform, Motion, PaintMatrix, SampledTransform};
use super::motion_pass::PreLayoutMotionSummary;
use super::paint_record::{DisplayItem, DisplayPayload, ElementPart, PaintChunk, PaintElement};
use super::paint_visuals::{PaintVisuals, compute_transform_origin};
use super::property_tree::{ClipId, EffectId, PropertyTrees, TransformId};
use super::retained::RetainedLayout;
use super::scroll::ScrollOffset;
use super::stacking::{has_backdrop_filter_op, has_foreground_filter_op};
use super::style::{ResolvedStyle, visual};
use super::style_interp::paint_bounds;
use super::text_decoration::{PropagatedDecorationSpec, spec_for_element};
use super::{LayoutStats, Scene, SceneCache, SceneKey, intersect_rect, next_scene_id, union_rect};

use super::incremental_eq::{paint_visuals_structural_equal, resolved_structural_equal};

impl SceneCache {
    /// 构建一份场景：选择全量或保留布局，优先走 Tier 1A/1B 增量发射，不满足前提时回退全量发射。
    pub(super) fn build_scene(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: Option<&PresentationDelta>,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) -> Result<Scene, SceneError> {
        let palette =
            crate::palette::RenderPalette::from_theme(env.theme()).map_err(|missing| {
                SceneError::MissingThemeToken {
                    token: missing.token(),
                }
            })?;
        let stats = self.build_layout(snapshot, delta, viewport, env, paths)?;
        let mut layout = self.layout.take().expect("a layout state after building");
        let (conditional_nodes, conditional_styles) = layout.resolve_size_conditions(
            snapshot,
            viewport,
            env,
            paths,
            &self.motion,
            &mut self.shaper,
        )?;
        let pre_summary = super::motion_pass::apply_pre_layout_motion(
            &mut layout,
            &mut self.motion,
            snapshot,
            viewport,
            env,
            stats.nodes_recomputed() > 0 || conditional_nodes > 0,
            &mut self.shaper,
        )?;
        let combined_stats = stats.plus_nodes(conditional_nodes, conditional_styles);

        // 尝试 O(K) Tier 1A / Tier 1B 增量发射；失败则无缝回退全量发射。
        if let Some(baseline) = self.emit_baseline.as_mut()
            && let Some(scene) = try_incremental_emit(
                baseline,
                &layout,
                &mut self.motion,
                &pre_summary,
                snapshot,
                viewport,
                env,
                paths,
                &mut self.shaper,
                combined_stats,
                palette,
                &mut self.a11y_generation,
            )
        {
            self.layout = Some(layout);
            return Ok(scene);
        }

        let result = super::layout::emit(
            &mut layout,
            &mut self.motion,
            pre_summary,
            snapshot,
            viewport,
            env,
            paths,
            &mut self.shaper,
            combined_stats,
            palette,
        );
        self.layout = Some(layout);
        match result {
            Ok((mut scene, raw_records, old_to_new)) => {
                let a11y_changed = match self.emit_baseline.as_ref() {
                    None => true,
                    Some(prev) => a11y_surface_changed(snapshot, &prev.scene, &scene),
                };
                if a11y_changed {
                    self.a11y_generation = self.a11y_generation.wrapping_add(1).max(1);
                }
                scene.a11y_generation = self.a11y_generation;
                self.emit_baseline = Some(RetainedEmitBaseline::from_full_emit(
                    scene.clone(),
                    snapshot,
                    viewport,
                    env,
                    paths,
                    palette,
                    raw_records,
                    &old_to_new,
                ));
                Ok(scene)
            }
            Err(err) => {
                self.emit_baseline = None;
                Err(err)
            }
        }
    }
}

/// 计算单条展示项在祖先效果树滤镜外扩与祖先裁剪约束下的有效世界绘制范围（单源真值）。
///
/// 供 `SpatialGrid`、`PaintCache::diff` 与局部编码共用，避免不同阶段对 `filter: blur(...)`
/// 或 `drop-shadow(...)` 祖先扩边产生语义分叉。
pub(crate) fn effective_paint_bounds(pt: &PropertyTrees, item: &DisplayItem) -> Rect {
    if !pt.effects.has_ancestor_filter_outset(item.effect_id) {
        return item.world_paint_bounds;
    }
    let world_mat = pt
        .transforms
        .world_with_offset(item.transform_id, item.local_offset);
    let local_bounds = match &item.payload {
        DisplayPayload::Element { element, .. } => element.bounds,
        DisplayPayload::Scrollbar(bar) => bar.track(),
    };
    let mut rect = world_mat.map_rect(local_bounds);
    let aa = world_mat.world_aa_margin();
    if aa > 0.0 && rect.width > 0.0 && rect.height > 0.0 {
        rect = Rect::new(
            rect.x - aa,
            rect.y - aa,
            rect.width + 2.0 * aa,
            rect.height + 2.0 * aa,
        );
    }
    pt.propagate_rect_through_effects(rect, item.clip_id, item.effect_id, true, true)
}

/// 增量发射单条脏展示项的新旧有效绘制范围记录。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PatchedItem {
    pub(crate) item_idx: u32,
    pub(crate) old_effective_bounds: Rect,
    pub(crate) new_effective_bounds: Rect,
}

/// 增量发射产出给 `PaintCache::diff` 的精确脏项清单。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ScenePatchManifest {
    /// 本次增量补丁所基于的上一帧 `Scene::id`；`PaintCache` 据此验证基线连续性。
    pub(crate) base_scene_id: u64,
    /// 按 `item_idx` 升序无重排列的变更展示项列表。
    pub(crate) patched_items: Vec<PatchedItem>,
}

/// 全量发射 `layout::emit` 的输出元组：构建完成的场景、逐节点发射记录与层叠重排下标映射。
pub(super) type FullEmitOutput = (
    Scene,
    HashMap<TaffyNodeId, NodeEmitRecord>,
    Vec<Option<u32>>,
);

/// 全量发射期间为单个已发射元素记录的静态上下文，供后续 Tier 1A/1B/1C 增量补丁 O(1) 定位。
#[derive(Clone, Debug)]
pub(super) struct NodeEmitRecord {
    pub(super) id: NodeId,
    pub(super) pre_order_idx: usize,
    pub(super) scene_element_idx: u32,
    /// 该元素在最终 `DisplayList::items` 中的下标（0 = 视口外剔除，1 = `Full`，2 = `BackdropOnly + ForegroundOnly`）。
    pub(super) item_indices: [u32; 2],
    pub(super) item_count: u8,
    pub(super) item_parts: [ElementPart; 2],
    pub(super) self_tid: TransformId,
    pub(super) self_local_offset: Point,
    /// 若本节点拥有独立的叶 `TransformNode`（无偏移合并），记录该句柄供 Tier 1C 就地更新矩阵。
    pub(super) own_transform_node: Option<TransformId>,
    pub(super) pos_in_parent: Point,
    pub(super) transform_ref_box: Rect,
    pub(super) self_clip_id: ClipId,
    pub(super) content_clip_id: ClipId,
    pub(super) self_effect_id: EffectId,
    /// 若本节点自身创建了独立 `EffectNode`（层叠上下文根），记录该句柄供 Tier 1B/1C 就地更新。
    pub(super) own_effect_node: Option<EffectId>,
    pub(super) local_rect: Rect,
    pub(super) border_origin: Point,
    pub(super) content_box: Rect,
    pub(super) padding: [f32; 4],
    pub(super) paint_clip_empty: bool,
    pub(super) clip_empty: bool,
    pub(super) clip_aabb: Rect,
    pub(super) has_filter_op: bool,
    pub(super) has_foreground: bool,
    pub(super) has_children: bool,
    pub(super) has_pseudos: bool,
    pub(super) has_scene_decorations: bool,
    pub(super) is_text_input: bool,
    pub(super) inherited_cursor: Cursor,
    pub(super) inherited_disabled: bool,
    pub(super) cursor_control: bool,
    pub(super) declared_prop_spec: Option<PropagatedDecorationSpec>,
    pub(super) cascade_transform: Option<CascadeTransform>,
    pub(super) target_transform: zenui_style::PaintTransform,
    pub(super) target_cascade_transform: Option<CascadeTransform>,
    pub(super) target_own_local: PaintMatrix,
    pub(super) parent_transform_animating: bool,
    pub(super) target_paint_visuals: Option<Arc<PaintVisuals>>,
    pub(super) paint_visuals: Option<Arc<PaintVisuals>>,
}

impl NodeEmitRecord {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        id: NodeId,
        pre_order_idx: usize,
        self_tid: TransformId,
        self_local_offset: Point,
        own_transform_node: Option<TransformId>,
        pos_in_parent: Point,
        transform_ref_box: Rect,
        self_clip_id: ClipId,
        content_clip_id: ClipId,
        self_effect_id: EffectId,
        own_effect_node: Option<EffectId>,
        local_rect: Rect,
        border_origin: Point,
        content_box: Rect,
        padding: [f32; 4],
        paint_clip_empty: bool,
        clip_empty: bool,
        clip_aabb: Rect,
        has_filter_op: bool,
        has_foreground: bool,
        has_children: bool,
        has_pseudos: bool,
        has_scene_decorations: bool,
        is_text_input: bool,
        inherited_cursor: Cursor,
        inherited_disabled: bool,
        cursor_control: bool,
        declared_prop_spec: Option<PropagatedDecorationSpec>,
        cascade_transform: Option<CascadeTransform>,
        target_transform: zenui_style::PaintTransform,
        target_cascade_transform: Option<CascadeTransform>,
        target_own_local: PaintMatrix,
        parent_transform_animating: bool,
        target_paint_visuals: Option<Arc<PaintVisuals>>,
        paint_visuals: Option<Arc<PaintVisuals>>,
    ) -> Self {
        Self {
            id,
            pre_order_idx,
            scene_element_idx: pre_order_idx as u32,
            item_indices: [0, 0],
            item_count: 0,
            item_parts: [ElementPart::Full, ElementPart::Full],
            self_tid,
            self_local_offset,
            own_transform_node,
            pos_in_parent,
            transform_ref_box,
            self_clip_id,
            content_clip_id,
            self_effect_id,
            own_effect_node,
            local_rect,
            border_origin,
            content_box,
            padding,
            paint_clip_empty,
            clip_empty,
            clip_aabb,
            has_filter_op,
            has_foreground,
            has_children,
            has_pseudos,
            has_scene_decorations,
            is_text_input,
            inherited_cursor,
            inherited_disabled,
            cursor_control,
            declared_prop_spec,
            cascade_transform,
            target_transform,
            target_cascade_transform,
            target_own_local,
            parent_transform_animating,
            target_paint_visuals,
            paint_visuals,
        }
    }
}

/// `SceneCache` 保留的上一帧发射基线（支撑 Tier 1A/1B 增量发射与 `a11y_generation` 延续）。
pub(super) struct RetainedEmitBaseline {
    pub(super) scene: Scene,
    pub(super) snapshot_revision: u64,
    pub(super) viewport: Viewport,
    pub(super) direction: Direction,
    pub(super) palette: RenderPalette,
    pub(super) high_contrast: bool,
    pub(super) forced_colors: bool,
    pub(super) system_colors: Option<zenui_style::cascade::SystemColorPalette>,
    pub(super) reduced_motion: bool,
    pub(super) focus_visible: bool,
    pub(super) show_access_keys: bool,
    pub(super) window_active: bool,
    pub(super) caret_width_tenths: u16,
    pub(super) scroll_offset: i32,
    pub(super) scroll_offsets: HashMap<NodeId, ScrollOffset>,
    pub(super) overlay_roots: Vec<NodeId>,
    pub(super) icons_version: u64,
    pub(super) images_version: u64,
    pub(super) hovered: Option<NodeId>,
    pub(super) pressed: Option<NodeId>,
    pub(super) focused: Option<NodeId>,
    pub(super) node_records: HashMap<TaffyNodeId, NodeEmitRecord>,
}

impl RetainedEmitBaseline {
    /// 全量发射结束后将 `pre_order_idx` 映射为最终 `scene_element_idx` 并反填 `DisplayList` 项下标。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_full_emit(
        scene: Scene,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        palette: RenderPalette,
        mut raw_records: HashMap<TaffyNodeId, NodeEmitRecord>,
        old_to_new: &[Option<u32>],
    ) -> Self {
        let mut elem_to_tnode: Vec<Option<TaffyNodeId>> = vec![None; scene.elements.len()];
        for (&tnode, rec) in &mut raw_records {
            if let Some(new_idx) = old_to_new.get(rec.pre_order_idx).copied().flatten() {
                rec.scene_element_idx = new_idx;
                if let Some(slot) = elem_to_tnode.get_mut(new_idx as usize) {
                    *slot = Some(tnode);
                }
            }
            rec.item_count = 0;
        }
        let live_len = scene
            .live_display_item_count
            .min(scene.display_list.items.len());
        for (item_idx, item) in scene.display_list.items.iter_prefix(live_len).enumerate() {
            let Some(el_idx) = item.scene_element_idx else {
                continue;
            };
            let DisplayPayload::Element { part, .. } = item.payload else {
                continue;
            };
            if let Some(tnode) = elem_to_tnode.get(el_idx as usize).copied().flatten()
                && let Some(rec) = raw_records.get_mut(&tnode)
                && (rec.item_count as usize) < 2
            {
                let slot = rec.item_count as usize;
                rec.item_indices[slot] = item_idx as u32;
                rec.item_parts[slot] = part;
                rec.item_count += 1;
            }
        }
        Self {
            scene,
            snapshot_revision: snapshot.revision(),
            viewport,
            direction: env.direction(),
            palette,
            high_contrast: env.high_contrast(),
            forced_colors: env.forced_colors(),
            system_colors: env.system_colors(),
            reduced_motion: env.reduced_motion(),
            focus_visible: env.focus_visible(),
            show_access_keys: env.access_keys_visible(),
            window_active: env.window_active(),
            caret_width_tenths: env.caret_width_tenths(),
            scroll_offset: env.scroll_offset(),
            scroll_offsets: env.scroll_offset_map(),
            overlay_roots: env.overlay_roots().to_vec(),
            icons_version: env.icons().version(),
            images_version: env.images().version(),
            hovered: effective_hovered(env, paths),
            pressed: effective_pressed(env, paths),
            focused: snapshot.focus(),
            node_records: raw_records,
        }
    }
}

/// Tier 1C 叶节点纯变换原地更新参数。
struct LeafTransformUpdate {
    tid: TransformId,
    new_local_mat: PaintMatrix,
    new_world: PaintMatrix,
    new_inv_world: Option<PaintMatrix>,
    new_visual_bounds: Rect,
    new_uia_bounds: Rect,
}

/// 单个待提交的增量节点补丁。
struct PreparedNodePatch {
    tnode: TaffyNodeId,
    scene_element_idx: u32,
    new_computed: Arc<zenui_style::cascade::ComputedStyle>,
    new_resolved: ResolvedStyle,
    new_cascade_transform: Option<CascadeTransform>,
    new_paint_visuals: Option<Arc<PaintVisuals>>,
    new_visual: super::Visual,
    new_checkbox_native_indicator: bool,
    new_hovered: bool,
    new_pointer_pressed: bool,
    new_focused: bool,
    new_cursor: Cursor,
    new_hit_transparent: bool,
    new_local_icon: Option<IconElement>,
    new_scene_icon: Option<Arc<IconElement>>,
    new_local_image: Option<ImageElement>,
    new_scene_image: Option<Arc<ImageElement>>,
    new_local_bounds: Rect,
    new_paint_bounds_world: Rect,
    new_world_paint_bounds: Rect,
    old_eff_bounds: [Rect; 2],
    new_has_filter_op: bool,
    opacity_update: Option<(EffectId, f32)>,
    transform_update: Option<LeafTransformUpdate>,
    can_shrink_bounds: bool,
}

/// 尝试执行 Tier 1A / Tier 1B 增量发射；若任意安全前置条件不满足则返回 `None` 走全量发射。
#[allow(clippy::too_many_arguments)]
pub(super) fn try_incremental_emit(
    baseline: &mut RetainedEmitBaseline,
    layout: &RetainedLayout,
    motion: &mut Motion,
    pre_summary: &PreLayoutMotionSummary,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    shaper: &mut TextShaper,
    stats: LayoutStats,
    palette: RenderPalette,
    a11y_generation: &mut u64,
) -> Option<Scene> {
    // 1. 全局安全前置条件检查（O(1) + O(scroll_containers)）。
    if stats.full_rebuilds() > 0
        || stats.nodes_recomputed() > 0
        || !pre_summary.incremental
        || layout.last_layout_was_full
        || layout.has_active_layout_animation
        || !layout.target_layout_rects.is_empty()
        || !layout.target_overlay_rects.is_empty()
        || layout.any_presence_nodes
        || !motion.presence_is_empty()
        || motion.has_legacy_overlay_activity()
        || !layout.overlays.is_empty()
        || !baseline.scene.exiting_overlay_roots.is_empty()
        || !baseline.scene.entered_overlay_roots.is_empty()
        || !baseline.scene.exited_overlay_roots.is_empty()
        || snapshot.revision() != baseline.snapshot_revision
        || snapshot.focus() != baseline.focused
        || viewport != baseline.viewport
        || env.direction() != baseline.direction
        || palette != baseline.palette
        || env.high_contrast() != baseline.high_contrast
        || env.forced_colors() != baseline.forced_colors
        || env.system_colors() != baseline.system_colors
        || env.reduced_motion() != baseline.reduced_motion
        || env.focus_visible() != baseline.focus_visible
        || env.access_keys_visible() != baseline.show_access_keys
        || env.window_active() != baseline.window_active
        || env.caret_width_tenths() != baseline.caret_width_tenths
        || env.scroll_offset() != baseline.scroll_offset
        || env.scroll_offset_map() != baseline.scroll_offsets
        || env.overlay_roots() != baseline.overlay_roots.as_slice()
    {
        return None;
    }

    // 2. 收集本帧全部可能发生视觉或状态变化的 Taffy 节点（严格 O(K)）。
    let cur_hovered = effective_hovered(env, paths);
    let cur_pressed = effective_pressed(env, paths);
    let mut dirty_tnodes: Vec<TaffyNodeId> = Vec::with_capacity(
        layout.last_style_dirty_nodes.len() + pre_summary.motion_updated_nodes.len() + 4,
    );
    dirty_tnodes.extend_from_slice(&layout.last_style_dirty_nodes);
    dirty_tnodes.extend_from_slice(&pre_summary.motion_updated_nodes);

    if cur_hovered != baseline.hovered {
        for id in [baseline.hovered, cur_hovered].into_iter().flatten() {
            let tnode = layout.element_node(id)?;
            dirty_tnodes.push(tnode);
        }
    }
    if cur_pressed != baseline.pressed {
        for id in [baseline.pressed, cur_pressed].into_iter().flatten() {
            let tnode = layout.element_node(id)?;
            dirty_tnodes.push(tnode);
        }
    }
    crate::sort_util::sort_taffy_nodes(&mut dirty_tnodes);
    dirty_tnodes.dedup();

    let next_key = SceneKey::new(
        snapshot.revision(),
        env.env_generation(),
        paths.generation(),
    )
    .with_asset_versions(env.icons().version(), env.images().version());

    // 3. 零变化快路径（例如指针在同元素内移动或无视觉变化）：零分配共享整棵场景。
    if dirty_tnodes.is_empty() {
        let base_id = baseline.scene.id;
        baseline.scene.id = next_scene_id();
        baseline.scene.key = next_key;
        baseline.icons_version = env.icons().version();
        baseline.images_version = env.images().version();
        baseline.scene.layout_stats = stats.with_nodes_emitted(0);
        baseline.scene.a11y_generation = *a11y_generation;
        baseline.scene.patch_manifest = Some(Arc::new(ScenePatchManifest {
            base_scene_id: base_id,
            patched_items: Vec::new(),
        }));
        motion.finish(&mut baseline.scene, pre_summary.clone(), Vec::new(), None);
        return Some(baseline.scene.clone());
    }

    // 4. 逐节点只读验证（任意单节点越出安全不变量立即回退全量发射，零半更新副作用）。
    let base_pt = &baseline.scene.property_trees;
    let base_elements = &baseline.scene.elements;
    let mut prepared: Vec<PreparedNodePatch> = Vec::with_capacity(dirty_tnodes.len());
    let mut any_opacity_tier1b = false;
    let mut any_transform_tier1c = false;
    let mut any_a11y_changed = false;

    for &tnode in &dirty_tnodes {
        let rec = baseline.node_records.get(&tnode)?;
        let meta = layout.meta.get(&tnode)?;
        let resolved = meta.resolved?;
        let key = meta.snapshot_key?;
        let element = layout.lookup_snapshot_element(snapshot, key)?;
        let prev_el = base_elements.get(rec.scene_element_idx as usize)?;
        let prev_resolved = prev_el.resolved;

        // 穷举校验 `ResolvedStyle` 与 `PaintVisuals` 的全部结构字段：
        // 任何非纯绘制字段变化（含影响 `overflow`/`backdrop-filter`/`mask` 圆角裁剪的圆角变更）立即回退全量发射；
        // 严格叶节点在满足独立 `TransformNode` / `EffectNode`、无自裁剪与无滤镜前提下允许 Tier 1C 纯变换更新。
        let corners_affect_effects = resolved.effective_overflow_x() != Overflow::Visible
            || resolved.effective_overflow_y() != Overflow::Visible
            || resolved.has_declared_backdrop_filter()
            || resolved.has_declared_mask();
        let target_style = meta.target_resolved.unwrap_or(resolved);
        let target_transform_unchanged = target_style.transform() == rec.target_transform
            && meta.target_cascade_transform == rec.target_cascade_transform
            && target_transform_inputs_equal(
                meta.target_paint_visuals.as_deref(),
                rec.target_paint_visuals.as_deref(),
            );
        let transform_changed = meta.cascade_transform != rec.cascade_transform
            || resolved.transform() != prev_resolved.transform();
        let can_leaf_transform = !rec.has_children
            && !rec.has_pseudos
            && !rec.is_text_input
            && !rec.has_scene_decorations
            && !prev_el.scroll_style().scroll_snap_align.is_active()
            && meta.slide.is_none()
            && rec.self_local_offset == Point::ZERO
            && rec.self_clip_id == rec.content_clip_id
            && resolved.effective_overflow_x() == Overflow::Visible
            && resolved.effective_overflow_y() == Overflow::Visible
            && resolved.has_declared_transform()
            && prev_resolved.has_declared_transform()
            && !resolved.has_declared_filter()
            && !prev_resolved.has_declared_filter()
            && !resolved.has_declared_backdrop_filter()
            && !prev_resolved.has_declared_backdrop_filter()
            && !resolved.has_declared_mask()
            && !prev_resolved.has_declared_mask()
            && !base_pt
                .effects
                .has_ancestor_filter_outset(rec.self_effect_id)
            && target_transform_unchanged
            && rec.own_effect_node.is_some()
            && rec
                .own_transform_node
                .is_some_and(|tid| base_pt.clips.get(rec.self_clip_id).transform_id != tid);
        if rec.has_pseudos
            || meta.slide.is_some()
            || !target_transform_unchanged
            || (transform_changed && !can_leaf_transform)
            || rec.has_scene_decorations
            || !resolved_structural_equal(
                resolved,
                prev_resolved,
                corners_affect_effects,
                can_leaf_transform,
            )
            || !paint_visuals_structural_equal(
                meta.paint_visuals.as_deref(),
                rec.paint_visuals.as_deref(),
                corners_affect_effects,
            )
            || resolve_element_clip_path_opt(rec, resolved, meta.paint_visuals.as_deref())
                != resolve_element_clip_path_opt(rec, prev_resolved, rec.paint_visuals.as_deref())
        {
            return None;
        }
        let focused = snapshot.focus() == Some(rec.id);
        if rec.is_text_input
            && (focused != prev_el.focused || meta.paint_visuals != rec.paint_visuals)
        {
            return None;
        }
        let new_visual = visual(meta.intrinsic?, element);
        if rec.has_children {
            let new_prop_spec = spec_for_element(
                resolved,
                meta.paint_visuals.as_deref(),
                element.disabled(),
                matches!(new_visual, super::Visual::Button { pressed: true }),
                shaper,
            );
            if new_prop_spec != rec.declared_prop_spec {
                return None;
            }
        }

        // 不透明度：同值走 Tier 1A；已有 `EffectNode` 且新旧均严格在 `(0, 1)` 走 Tier 1B；
        // 若节点声明了预分配 Backdrop Root 的 `will-change`（如 `will-change: opacity`），
        // 则允许在 `(0, 1]` 区间内跨 `1.0` 直接走 Tier 1B 增量更新，跨越 `0.0` 仍回退全量发射。
        let old_op = prev_resolved.opacity().clamp(0.0, 1.0);
        let new_op = resolved.opacity().clamp(0.0, 1.0);
        let preallocated_backdrop_root = resolved.will_change().is_backdrop_root()
            && prev_resolved.will_change().is_backdrop_root();
        let opacity_update = if (new_op - old_op).abs() <= f32::EPSILON {
            None
        } else if let Some(eid) = rec.own_effect_node
            && old_op > 0.0
            && new_op > 0.0
            && (preallocated_backdrop_root || (old_op < 1.0 && new_op < 1.0))
        {
            any_opacity_tier1b = true;
            Some((eid, new_op))
        } else {
            return None;
        };

        // 仅在变换更新或含图标元素时求值与全量发射同源的自身局部 2D 矩阵，确保 `own_transform_identity` 与 `animated_scale` 零分叉。
        let computed_own_local = (transform_changed || meta.icon.is_some()).then(|| {
            let local_origin =
                compute_transform_origin(rec.transform_ref_box, meta.paint_visuals.as_deref());
            SampledTransform::from_pair(resolved.transform(), meta.cascade_transform.clone())
                .to_matrix(rec.transform_ref_box, local_origin)
        });

        // Tier 1C：严格叶节点纯 2D 变换（例如 `animate-spin` 旋转图标）就地重算世界矩阵与包围盒。
        let transform_update = if transform_changed {
            let own_tid = rec.own_transform_node?;
            let own_local = computed_own_local.expect("computed when transform_changed");
            let new_local_mat =
                PaintMatrix::translate(rec.pos_in_parent.x, rec.pos_in_parent.y).then(own_local);
            let parent_world = base_pt
                .transforms
                .get(own_tid)
                .parent
                .map_or(PaintMatrix::IDENTITY, |p| base_pt.transforms.get(p).world);
            let new_world = parent_world.then(new_local_mat);
            let new_inv_world = new_world.inverse();
            let new_visual_bounds = new_world.map_rect(rec.local_rect);
            if !leaf_transform_preserves_scroll_extents(
                layout,
                &baseline.scene,
                base_pt,
                own_tid,
                tnode,
                prev_el,
                new_visual_bounds,
            ) {
                return None;
            }
            let new_uia_bounds = intersect_rect(
                new_visual_bounds,
                base_pt.clips.get(rec.self_clip_id).overflow_world_aabb,
            );
            any_transform_tier1c = true;
            Some(LeafTransformUpdate {
                tid: own_tid,
                new_local_mat,
                new_world,
                new_inv_world,
                new_visual_bounds,
                new_uia_bounds,
            })
        } else {
            None
        };
        let eff_world = transform_update
            .as_ref()
            .map_or(prev_el.world_transform, |u| u.new_world);
        let eff_visual_bounds = transform_update
            .as_ref()
            .map_or(prev_el.visual_bounds, |u| u.new_visual_bounds);
        let eff_uia_bounds = transform_update
            .as_ref()
            .map_or(prev_el.uia_bounds, |u| u.new_uia_bounds);
        let a11y_changed = eff_uia_bounds != prev_el.uia_bounds
            && !crate::accessibility::is_decorative_content(element);
        any_a11y_changed |= a11y_changed;

        // 光标继承检查：容器修改光标可能影响后代继承，回退全量发射；叶节点则 100% 局部。
        let effective_disabled = rec.inherited_disabled || element.disabled();
        let cursor_disabled = effective_disabled || element.aria_disabled();
        let mut new_cursor = meta.cursor.unwrap_or(rec.inherited_cursor);
        if cursor_disabled && (rec.cursor_control || rec.inherited_cursor == Cursor::NotAllowed) {
            new_cursor = Cursor::NotAllowed;
        }
        if rec.has_children && new_cursor != prev_el.cursor {
            return None;
        }

        let css_visible = resolved.is_css_visible();
        let stroke_width_explicit = meta
            .written_explicit
            .contains(zenui_style::cascade::StandardProperty::StrokeWidth);
        let own_local = computed_own_local.unwrap_or(PaintMatrix::IDENTITY);
        let own_transform_identity = own_local.is_identity();
        let transform_origin_default_center = meta
            .paint_visuals
            .as_deref()
            .is_none_or(|v| v.transform_origin.is_none());
        let animated_scale = own_local != rec.target_own_local || rec.parent_transform_animating;
        let new_local_icon = css_visible
            .then_some(meta.icon.as_ref())
            .flatten()
            .map(|entry| {
                IconElement::new(
                    entry.glyph.clone(),
                    rec.content_box,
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
        let new_scene_icon = new_local_icon
            .as_ref()
            .map(|ic| Arc::new(ic.clone().translated(rec.border_origin)));
        let new_local_image = css_visible
            .then_some(meta.image.as_ref())
            .flatten()
            .map(|content| {
                ImageElement::new(
                    content,
                    rec.content_box,
                    resolved.object_fit(),
                    resolved.image_align_x(),
                    resolved.image_align_y(),
                    resolved.direction(),
                )
            });
        // 图标或图像从有到无 / 从无到有，或图像占位态发生翻转会影响 `foreground_hit_rects` /
        // `image_item_indices`，回退全量发射。
        if new_local_icon.is_some() != prev_el.icon.is_some()
            || new_local_image.is_some() != prev_el.image.is_some()
            || new_local_image.as_ref().map(ImageElement::is_placeholder)
                != prev_el.image.as_ref().map(|im| im.is_placeholder())
        {
            return None;
        }
        let new_scene_image = new_local_image
            .as_ref()
            .map(|im| Arc::new(im.clone().translated(rec.border_origin)));

        // 获取已有局部绘制记录中的不变几何载荷（字形、装饰、caret 等）。
        let prev_pe: Option<&Arc<PaintElement>> = if rec.item_count > 0 {
            match &baseline.scene.display_list.items[rec.item_indices[0] as usize].payload {
                DisplayPayload::Element { element, .. } => Some(element),
                DisplayPayload::Scrollbar(_) => None,
            }
        } else {
            None
        };
        let local_runs = prev_pe.map_or(&[][..], |pe| &pe.text[..]);
        let local_decs = prev_pe.map_or(&[][..], |pe| &pe.decorations[..]);
        let local_prop = prev_pe.map_or(&[][..], |pe| &pe.propagated_decorations[..]);
        let caret = prev_pe.and_then(|pe| pe.caret);
        let is_placeholder_text = prev_pe.is_some_and(|pe| pe.is_placeholder_text);

        let outline_extent = if resolved.outline_width() > 0.0 {
            (resolved.outline_offset() + resolved.outline_width()).max(0.0)
        } else {
            0.0
        };
        let (local_ink_bounds, local_bounds) = paint_bounds(
            rec.local_rect,
            local_runs,
            local_decs,
            local_prop,
            caret,
            new_local_icon.as_ref(),
            outline_extent,
            resolved,
            meta.paint_visuals.as_deref(),
            is_placeholder_text,
        );
        let paint_bounds_world = eff_world.map_rect(local_bounds);
        let ink_world = eff_world.map_rect(local_ink_bounds);
        let world_paint_bounds = if transform_update.is_some() {
            compute_world_paint_bounds_with_matrix(
                eff_world,
                &base_pt.transforms,
                &base_pt.clips,
                rec.self_clip_id,
                local_bounds,
            )
        } else {
            compute_world_paint_bounds(
                &base_pt.transforms,
                &base_pt.clips,
                rec.self_tid,
                rec.self_local_offset,
                rec.self_clip_id,
                local_bounds,
            )
        };
        let prev_hit_visible = prev_resolved.is_css_visible()
            && !rec.clip_empty
            && overlaps_clip(prev_el.visual_bounds, rec.clip_aabb);
        let hit_visible =
            css_visible && !rec.clip_empty && overlaps_clip(eff_visual_bounds, rec.clip_aabb);
        // 若命中可见性在视口剔除与可见间翻转，会改变 `Scene::visible`，回退全量发射。
        if hit_visible != prev_hit_visible {
            return None;
        }
        let paint_visible = hit_visible
            || (css_visible
                && !rec.paint_clip_empty
                && base_pt.rect_paint_visible(ink_world, rec.self_clip_id, rec.self_effect_id));

        // 若条目在视口剔除与可见间翻转，回退全量发射。
        if paint_visible != (rec.item_count > 0) {
            return None;
        }
        // 前景内容有无变化可能改变层叠上下文根的 `Full` / `BackdropOnly + ForegroundOnly` 拆分状态。
        let new_checkbox_native_indicator =
            matches!(new_visual, super::Visual::Checkbox { checked: true })
                && element.child_count() == 0;
        let new_has_foreground = !local_runs.is_empty()
            || !local_decs.is_empty()
            || !local_prop.is_empty()
            || caret.is_some()
            || new_local_icon.is_some()
            || new_local_image.is_some()
            || resolved.outline_width() > 0.0
            || new_checkbox_native_indicator;
        if new_has_foreground != rec.has_foreground {
            return None;
        }

        // 若绘制范围发生变化，检查是否位于活跃滤镜祖先下或超出既有块边界（保持 `EffectSpan.world_bounds` 严格精确）。
        let mut old_eff_bounds = [Rect::new(0.0, 0.0, 0.0, 0.0); 2];
        if rec.item_count > 0 {
            let old_wb =
                baseline.scene.display_list.items[rec.item_indices[0] as usize].world_paint_bounds;
            if world_paint_bounds != old_wb
                && has_active_filter_ancestor(base_pt, rec.self_effect_id)
            {
                return None;
            }
            for (slot, dst) in old_eff_bounds
                .iter_mut()
                .enumerate()
                .take(rec.item_count as usize)
            {
                let old_item = &baseline.scene.display_list.items[rec.item_indices[slot] as usize];
                *dst = effective_paint_bounds(base_pt, old_item);
            }
        }

        let new_has_filter_op =
            paint_visible && element_has_filter_op_parts(resolved, meta.paint_visuals.as_deref());
        if new_has_filter_op != rec.has_filter_op {
            return None;
        }

        let hovered = hovered_self(env, paths, rec.id);
        let pointer_pressed = pressed_self(env, paths, rec.id);
        let hit_transparent =
            meta.hit_transparent || resolved.pointer_events() == PointerEventsVal::None;
        let can_shrink_bounds = transform_update.is_some() && rec.own_effect_node.is_some();

        let new_computed = meta
            .computed
            .clone()
            .or_else(|| {
                layout
                    .cascade
                    .cached(element.key())
                    .map(|c| Arc::clone(&c.style))
            })
            .unwrap_or_else(|| Arc::new(zenui_style::cascade::ComputedStyle::default()));
        prepared.push(PreparedNodePatch {
            tnode,
            scene_element_idx: rec.scene_element_idx,
            new_computed,
            new_resolved: resolved,
            new_cascade_transform: meta.cascade_transform.clone(),
            new_paint_visuals: meta.paint_visuals.clone(),
            new_visual,
            new_checkbox_native_indicator,
            new_hovered: hovered,
            new_pointer_pressed: pointer_pressed,
            new_focused: focused,
            new_cursor,
            new_hit_transparent: hit_transparent,
            new_local_icon,
            new_scene_icon,
            new_local_image,
            new_scene_image,
            new_local_bounds: local_bounds,
            new_paint_bounds_world: paint_bounds_world,
            new_world_paint_bounds: world_paint_bounds,
            old_eff_bounds,
            new_has_filter_op,
            opacity_update,
            transform_update,
            can_shrink_bounds,
        });
    }

    // 检查若任何非 Tier-1C 独立叶效果条目 `world_paint_bounds` 收缩导致容器包围盒无法 O(1) 精确维护，则回退全量发射。
    for patch in &prepared {
        if patch.can_shrink_bounds {
            continue;
        }
        let rec = baseline.node_records.get(&patch.tnode)?;
        if rec.item_count == 0 {
            continue;
        }
        let old_wb =
            baseline.scene.display_list.items[rec.item_indices[0] as usize].world_paint_bounds;
        if patch.new_world_paint_bounds != old_wb
            && !rect_contains(patch.new_world_paint_bounds, old_wb)
        {
            return None;
        }
    }

    // 5. 所有验证全部通过：原地推进 `baseline.scene`（若调用方未持有旧帧引用，`Arc::make_mut`
    //    直接就地覆写零分配；若调用方仍持有旧帧引用则按需写时复制，绝不污染历史快照）。
    let base_id = baseline.scene.id;
    baseline.scene.id = next_scene_id();
    baseline.scene.key = next_key;

    let mut dirty_items_map: HashMap<u32, (Rect, Rect)> =
        HashMap::with_capacity(prepared.len() * 2);
    let mut any_bounds_changed = false;

    if any_opacity_tier1b || any_transform_tier1c {
        let pt_mut = Arc::make_mut(&mut baseline.scene.property_trees);
        for patch in &prepared {
            if let Some((eid, new_op)) = patch.opacity_update {
                pt_mut.effects.set_opacity(eid, new_op);
            }
            if let Some(tr) = &patch.transform_update {
                pt_mut
                    .transforms
                    .update_leaf_local_matrix(tr.tid, tr.new_local_mat);
            }
        }
    }

    {
        let elements_mut = Arc::make_mut(&mut baseline.scene.elements);
        let mut grid_dirty: Vec<(u32, Rect, Rect)> = Vec::new();
        for patch in &prepared {
            let rec = &baseline.node_records[&patch.tnode];
            let el = &mut elements_mut[patch.scene_element_idx as usize];
            el.visual = patch.new_visual;
            el.computed = patch.new_computed.clone();
            el.resolved = patch.new_resolved;
            el.hovered = patch.new_hovered;
            el.pointer_pressed = patch.new_pointer_pressed;
            el.focused = patch.new_focused;
            el.cursor = patch.new_cursor;
            el.hit_transparent = patch.new_hit_transparent;
            el.icon = patch.new_scene_icon.clone();
            el.image = patch.new_scene_image.clone();
            el.paint_bounds = patch.new_paint_bounds_world;
            if let Some(tr) = &patch.transform_update {
                el.world_transform = tr.new_world;
                el.inv_world_transform = tr.new_inv_world;
                el.visual_bounds = tr.new_visual_bounds;
                el.uia_bounds = tr.new_uia_bounds;
            }

            if rec.item_count == 0 {
                continue;
            }
            let first_idx = rec.item_indices[0] as usize;
            let new_pe = {
                let prev_item = &baseline.scene.display_list.items[first_idx];
                let DisplayPayload::Element {
                    element: prev_pe, ..
                } = &prev_item.payload
                else {
                    continue;
                };
                Arc::new(PaintElement {
                    paint_key: prev_pe.paint_key,
                    id: prev_pe.id,
                    rect: prev_pe.rect,
                    bounds: patch.new_local_bounds,
                    visual: patch.new_visual,
                    resolved: patch.new_resolved,
                    paint_visuals: patch.new_paint_visuals.clone(),
                    padding: rec.padding,
                    disabled: prev_pe.disabled,
                    hovered: patch.new_hovered,
                    pointer_pressed: patch.new_pointer_pressed,
                    is_placeholder_text: prev_pe.is_placeholder_text,
                    selection_paint: prev_pe.selection_paint,
                    decorations: prev_pe.decorations.clone(),
                    propagated_decorations: prev_pe.propagated_decorations.clone(),
                    text: prev_pe.text.clone(),
                    caret: prev_pe.caret,
                    caret_clamp_x: prev_pe.caret_clamp_x,
                    icon: patch.new_local_icon.clone(),
                    image: patch.new_local_image.clone(),
                    foreground_hit_rects: prev_pe.foreground_hit_rects.clone(),
                    window_frame_overlay: prev_pe.window_frame_overlay,
                    checkbox_native_indicator: patch.new_checkbox_native_indicator,
                })
            };
            for slot in 0..(rec.item_count as usize) {
                let item_idx = rec.item_indices[slot];
                let old_eff_b = patch.old_eff_bounds[slot];
                let new_item = {
                    let old_item = &baseline.scene.display_list.items[item_idx as usize];
                    let part = rec.item_parts[slot];
                    let has_filter_op = match part {
                        ElementPart::Full => patch.new_has_filter_op,
                        ElementPart::BackdropOnly => has_backdrop_filter_op(&new_pe),
                        ElementPart::ForegroundOnly => has_foreground_filter_op(&new_pe),
                    };
                    DisplayItem {
                        key: old_item.key,
                        owner_id: old_item.owner_id,
                        scene_element_idx: old_item.scene_element_idx,
                        transform_id: old_item.transform_id,
                        clip_id: old_item.clip_id,
                        effect_id: old_item.effect_id,
                        local_offset: old_item.local_offset,
                        world_paint_bounds: patch.new_world_paint_bounds,
                        has_filter_op,
                        payload: DisplayPayload::Element {
                            element: Arc::clone(&new_pe),
                            part,
                        },
                    }
                };
                let new_eff_b = effective_paint_bounds(&baseline.scene.property_trees, &new_item);
                if new_eff_b != old_eff_b {
                    any_bounds_changed = true;
                    grid_dirty.push((item_idx, old_eff_b, new_eff_b));
                }
                baseline
                    .scene
                    .display_list
                    .items
                    .set(item_idx as usize, new_item);
                dirty_items_map
                    .entry(item_idx)
                    .and_modify(|entry| {
                        entry.0 = union_non_empty(entry.0, old_eff_b);
                        entry.1 = union_non_empty(entry.1, new_eff_b);
                    })
                    .or_insert((old_eff_b, new_eff_b));
            }
        }
        if grid_dirty.iter().any(|&(_, old_b, new_b)| {
            baseline
                .scene
                .display_list
                .spatial_grid
                .footprint_differs(old_b, new_b)
        }) {
            let grid_mut = Arc::make_mut(&mut baseline.scene.display_list.spatial_grid);
            for (item_idx, old_b, new_b) in grid_dirty {
                grid_mut.update_item(item_idx, old_b, new_b);
            }
        }
    }

    if any_opacity_tier1b {
        // O(1) 定位每个 Tier 1B 变动的 `EffectSpan`，将未在补丁中登记的其余子项记入补丁清单。
        for patch in &prepared {
            if let Some((eid, _)) = patch.opacity_update
                && let Some(span_idx) = baseline.scene.display_list.span_of_effect(eid)
            {
                let span = baseline.scene.display_list.effect_spans[span_idx as usize];
                for item_idx in span.item_start..span.item_end {
                    dirty_items_map.entry(item_idx).or_insert_with(|| {
                        let item = &baseline.scene.display_list.items[item_idx as usize];
                        let eb = effective_paint_bounds(&baseline.scene.property_trees, item);
                        (eb, eb)
                    });
                }
            }
        }
    }

    if any_bounds_changed {
        update_container_bounds_for_patched(
            &mut baseline.scene,
            &baseline.node_records,
            &prepared,
            &dirty_items_map,
        );
    }

    // 同步 `RetainedEmitBaseline` 中被修改节点的元数据缓存（如 `paint_visuals` / `cascade_transform`），避免下一帧误判差异。
    for patch in &prepared {
        if let Some(rec) = baseline.node_records.get_mut(&patch.tnode) {
            rec.paint_visuals = patch.new_paint_visuals.clone();
            rec.cascade_transform = patch.new_cascade_transform.clone();
        }
    }

    let mut patched_items: Vec<PatchedItem> = dirty_items_map
        .into_iter()
        .map(
            |(item_idx, (old_effective_bounds, new_effective_bounds))| PatchedItem {
                item_idx,
                old_effective_bounds,
                new_effective_bounds,
            },
        )
        .collect();
    crate::sort_util::sort_by_u64_key(&mut patched_items, |p| u64::from(p.item_idx));

    if any_a11y_changed {
        *a11y_generation = a11y_generation.wrapping_add(1).max(1);
    }
    baseline.scene.a11y_generation = *a11y_generation;
    baseline.scene.layout_stats = stats.with_nodes_emitted(prepared.len() as u64);
    baseline.scene.patch_manifest = Some(Arc::new(ScenePatchManifest {
        base_scene_id: base_id,
        patched_items,
    }));
    motion.finish(&mut baseline.scene, pre_summary.clone(), Vec::new(), None);

    baseline.icons_version = env.icons().version();
    baseline.images_version = env.images().version();
    baseline.hovered = cur_hovered;
    baseline.pressed = cur_pressed;
    baseline.focused = snapshot.focus();
    Some(baseline.scene.clone())
}

fn update_container_bounds_for_patched(
    scene: &mut Scene,
    records: &HashMap<TaffyNodeId, NodeEmitRecord>,
    prepared: &[PreparedNodePatch],
    dirty_items: &HashMap<u32, (Rect, Rect)>,
) {
    // 快速路径：若本帧全部变更条目均为 Tier 1C 独立叶效果节点、无滤镜外扩，且其新旧包围盒
    // 严格落在父效果节点既有 `subtree_world_bounds` 的内部（既不扩界也不触及父边界导致收缩），
    // 则父级及以上所有祖先效果节点的 `subtree_world_bounds` 数学上严格不变，跳过 O(N) `finalize()` 与全 span 扫描。
    let all_interior_leaves = !prepared.is_empty() && {
        let mut exact_items = 0usize;
        let mut ok = true;
        for patch in prepared {
            if !patch.can_shrink_bounds {
                ok = false;
                break;
            }
            let Some(rec) = records.get(&patch.tnode) else {
                ok = false;
                break;
            };
            let Some(own_eid) = rec.own_effect_node else {
                ok = false;
                break;
            };
            exact_items += rec.item_count as usize;
            let node = scene.property_trees.effects.get(own_eid);
            if node.world_filter_outset.iter().any(|&v| v > 0.0)
                || node.has_active_filter()
                || node.has_active_backdrop_filter()
            {
                ok = false;
                break;
            }
            // 校验 `own_eid` 确为叶效果段且其全部直属展示项即 `rec.item_indices`，避免漏更新子效果或父效果。
            let span_idx = scene
                .display_list
                .effect_to_span
                .get(own_eid.0 as usize)
                .copied()
                .unwrap_or(u32::MAX);
            if span_idx == u32::MAX {
                ok = false;
                break;
            }
            let span = scene.display_list.effect_spans[span_idx as usize];
            if span.item_end.saturating_sub(span.item_start) != u32::from(rec.item_count)
                || scene
                    .display_list
                    .effect_spans
                    .get(span_idx as usize + 1)
                    .is_some_and(|next| next.parent_span == Some(span_idx))
            {
                ok = false;
                break;
            }
            if !(0..(rec.item_count as usize)).all(|slot| {
                scene.display_list.items[rec.item_indices[slot] as usize].effect_id == own_eid
            }) {
                ok = false;
                break;
            }
            let old_wb = node.own_world_bounds;
            let new_wb = if rec.item_count > 0 {
                patch.new_world_paint_bounds
            } else {
                Rect::new(0.0, 0.0, 0.0, 0.0)
            };
            if let Some(parent_eid) = node.parent {
                let parent_node = scene.property_trees.effects.get(parent_eid);
                if parent_node.world_filter_outset.iter().any(|&v| v > 0.0) {
                    ok = false;
                    break;
                }
                let pb = parent_node.subtree_world_bounds;
                let new_inside = new_wb.width <= 0.0
                    || new_wb.height <= 0.0
                    || (pb.width > 0.0 && pb.height > 0.0 && rect_contains(pb, new_wb));
                let old_strictly_interior = old_wb.width <= 0.0
                    || old_wb.height <= 0.0
                    || (pb.width > 0.0
                        && pb.height > 0.0
                        && old_wb.x > pb.x
                        && old_wb.y > pb.y
                        && old_wb.right() < pb.right()
                        && old_wb.bottom() < pb.bottom());
                if !new_inside || !old_strictly_interior {
                    ok = false;
                    break;
                }
            } else {
                ok = false;
                break;
            }
        }
        ok && exact_items == dirty_items.len()
    };

    let find_chunk = |chunks: &[PaintChunk], item_idx: u32| -> Option<usize> {
        chunks
            .binary_search_by(|c: &PaintChunk| {
                if item_idx < c.item_start {
                    std::cmp::Ordering::Greater
                } else if item_idx >= c.item_end {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .ok()
    };

    if all_interior_leaves {
        let pt = Arc::make_mut(&mut scene.property_trees);
        let chunks = Arc::make_mut(&mut scene.display_list.chunks);
        let spans = Arc::make_mut(&mut scene.display_list.effect_spans);
        let items = &scene.display_list.items;
        let effect_to_span = &scene.display_list.effect_to_span;
        for patch in prepared {
            let Some(rec) = records.get(&patch.tnode) else {
                continue;
            };
            if let Some(own_eid) = rec.own_effect_node {
                let wb = if rec.item_count > 0 {
                    patch.new_world_paint_bounds
                } else {
                    Rect::new(0.0, 0.0, 0.0, 0.0)
                };
                pt.effects.set_own_world_bounds(own_eid, wb);
                if let Some(&span_idx) = effect_to_span.get(own_eid.0 as usize)
                    && span_idx != u32::MAX
                {
                    spans[span_idx as usize].world_bounds = wb;
                }
            }
            for slot in 0..(rec.item_count as usize) {
                let item_idx = rec.item_indices[slot];
                if let Some(chunk_idx) = find_chunk(chunks, item_idx) {
                    let c = &mut chunks[chunk_idx];
                    let mut acc = Rect::new(0.0, 0.0, 0.0, 0.0);
                    for idx in c.item_start..c.item_end {
                        acc = union_non_empty(acc, items[idx as usize].world_paint_bounds);
                    }
                    c.world_bounds = acc;
                }
            }
        }
        return;
    }

    let pt = Arc::make_mut(&mut scene.property_trees);
    let chunks = Arc::make_mut(&mut scene.display_list.chunks);
    let spans = Arc::make_mut(&mut scene.display_list.effect_spans);
    let items = &scene.display_list.items;

    // Tier 1C 独立叶效果节点直接覆写 `own_world_bounds` 并精确重算其仅含自身条目的 `PaintChunk`，
    // 使旋转图标外接框收缩时与全量发射保持 100% 一致。
    let mut exact_effect_ids: Vec<EffectId> = Vec::new();
    for patch in prepared {
        if !patch.can_shrink_bounds {
            continue;
        }
        let Some(rec) = records.get(&patch.tnode) else {
            continue;
        };
        if let Some(own_eid) = rec.own_effect_node {
            let wb = if rec.item_count > 0 {
                patch.new_world_paint_bounds
            } else {
                Rect::new(0.0, 0.0, 0.0, 0.0)
            };
            pt.effects.set_own_world_bounds(own_eid, wb);
            exact_effect_ids.push(own_eid);
        }
        for slot in 0..(rec.item_count as usize) {
            let item_idx = rec.item_indices[slot];
            if let Some(chunk_idx) = find_chunk(chunks, item_idx) {
                let c = &mut chunks[chunk_idx];
                let mut acc = Rect::new(0.0, 0.0, 0.0, 0.0);
                for idx in c.item_start..c.item_end {
                    acc = union_non_empty(acc, items[idx as usize].world_paint_bounds);
                }
                c.world_bounds = acc;
            }
        }
    }

    for &item_idx in dirty_items.keys() {
        let item = &items[item_idx as usize];
        if exact_effect_ids.contains(&item.effect_id) {
            continue;
        }
        let wb = item.world_paint_bounds;
        if wb.width <= 0.0 || wb.height <= 0.0 {
            continue;
        }
        pt.effects.include_bounds(item.effect_id, wb);
        if let Some(chunk_idx) = find_chunk(chunks, item_idx) {
            chunks[chunk_idx].world_bounds = union_non_empty(chunks[chunk_idx].world_bounds, wb);
        }
    }
    pt.effects.finalize(&pt.transforms);
    for span in spans.iter_mut() {
        span.world_bounds = pt.effects.get(span.effect_id).subtree_world_bounds;
    }
}

fn has_active_filter_ancestor(pt: &PropertyTrees, mut eid: EffectId) -> bool {
    while eid != EffectId::ROOT {
        let node = pt.effects.get(eid);
        if node.needs_offscreen_slot() {
            return true;
        }
        match node.parent {
            Some(parent) => eid = parent,
            None => break,
        }
    }
    false
}

/// 校验目标变换的原点与参考盒输入在增量路径中未发生变更（避免 `transform-origin`/`transform-box`
/// 过渡启动期当前帧仍未变化，却提前改变了 `target_visual_bounds` / `target_world_transform`）。
fn target_transform_inputs_equal(a: Option<&PaintVisuals>, b: Option<&PaintVisuals>) -> bool {
    let key = |v: Option<&PaintVisuals>| {
        v.map(|p| (p.transform_origin, p.transform_box))
            .unwrap_or((None, zenui_style::cascade::TransformBoxVal::ViewBox))
    };
    key(a) == key(b)
}

/// 校验 Tier 1C 叶节点变换更新不会改变任何祖先滚动容器或窗口根的 `content_extent` / `max_offset`。
///
/// 在全量 `scroll::measure` 中，带声明变换的节点会将其变换后边界正向传播至未裁剪的祖先滚动容器与窗口根。
/// 仅当变换树全部祖先节点逐级均为纯平移（排除相互抵消的旋转/缩放）、处于普通内容层、节点与未裁剪祖先均
/// 为流内定位，且新旧视觉边界在对应滚动容器世界坐标系下均严格小于容器与根的内容极限时，原地变换更新才与
/// 全量发射严格等价。
fn leaf_transform_preserves_scroll_extents(
    layout: &RetainedLayout,
    scene: &Scene,
    pt: &PropertyTrees,
    own_tid: TransformId,
    tnode: TaffyNodeId,
    prev_el: &super::SceneElement,
    new_visual_bounds: Rect,
) -> bool {
    if prev_el.layer != super::SceneLayer::Content {
        return false;
    }
    let mut ancestor_tid = pt.transforms.get(own_tid).parent;
    while let Some(tid) = ancestor_tid {
        let node = pt.transforms.get(tid);
        if !node.local.is_pure_translation() {
            return false;
        }
        ancestor_tid = node.parent;
    }
    let old_vb = prev_el.visual_bounds;
    if !(old_vb.x.is_finite()
        && old_vb.y.is_finite()
        && old_vb.width.is_finite()
        && old_vb.height.is_finite()
        && new_visual_bounds.x.is_finite()
        && new_visual_bounds.y.is_finite()
        && new_visual_bounds.width.is_finite()
        && new_visual_bounds.height.is_finite())
    {
        return false;
    }
    let mut clamped_x = false;
    let mut clamped_y = false;
    let mut cur = Some(tnode);
    while let Some(node) = cur {
        if let Some(meta) = layout.meta.get(&node) {
            if meta.style.as_ref().is_some_and(|s| {
                matches!(
                    s.position,
                    taffy::prelude::Position::Absolute | taffy::prelude::Position::Fixed
                )
            }) {
                return false;
            }
            if node != tnode
                && let Some(resolved) = meta.resolved
            {
                if let super::build::Kind::Element(ancestor_id) = meta.kind
                    && let Some(sc) = scene.scroll_container(Some(ancestor_id))
                {
                    let Some(sc_el) = scene.node(ancestor_id) else {
                        return false;
                    };
                    if !sc_el.world_transform.is_pure_translation() {
                        return false;
                    }
                    // 将未变换的 `ScrollContainer::padding_box` / `content_{width,height}` 映射到世界坐标，
                    // 精确抵消滚动容器自身及其祖先的 CSS 平移（同时保留容器与叶子之间的子平移）。
                    let sc_world_origin = sc_el.world_transform.map_point(Point::ZERO);
                    let sc_right = sc_world_origin.x + (sc.padding_box().x - sc_el.rect.x)
                        - sc.offset().x() as f32
                        + sc.content_width();
                    let sc_bottom = sc_world_origin.y + (sc.padding_box().y - sc_el.rect.y)
                        - sc.offset().y() as f32
                        + sc.content_height();
                    if !clamped_x
                        && (old_vb.right() + 0.5 >= sc_right
                            || new_visual_bounds.right() + 0.5 >= sc_right)
                    {
                        return false;
                    }
                    if !clamped_y
                        && (old_vb.bottom() + 0.5 >= sc_bottom
                            || new_visual_bounds.bottom() + 0.5 >= sc_bottom)
                    {
                        return false;
                    }
                }
                clamped_x |= resolved.effective_overflow_x().clips() || resolved.contain().layout();
                clamped_y |= resolved.effective_overflow_y().clips() || resolved.contain().layout();
                if clamped_x && clamped_y {
                    return true;
                }
            }
        }
        cur = layout.tree.parent(node);
    }
    if !clamped_y {
        let dy = prev_el.content_rect.y - prev_el.rect.y;
        let root_bottom = scene.content_extent().height;
        if old_vb.bottom() + dy + 0.5 >= root_bottom
            || new_visual_bounds.bottom() + dy + 0.5 >= root_bottom
        {
            return false;
        }
    }
    true
}

fn element_has_filter_op_parts(resolved: ResolvedStyle, visuals: Option<&PaintVisuals>) -> bool {
    if resolved.shadow().is_some_and(|s| s.blur() > 0.0) {
        return true;
    }
    let Some(v) = visuals else {
        return false;
    };
    let box_blur = v
        .box_shadows
        .as_deref()
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0));
    let ts_blur = v
        .text_shadows
        .as_deref()
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0));
    let sel_blur = v
        .selection_visual
        .as_ref()
        .and_then(|s| s.text_shadows.as_deref())
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0));
    let ph_blur = v
        .placeholder_visual
        .as_ref()
        .and_then(|p| p.text_shadows.as_deref())
        .is_some_and(|list| list.iter().any(|s| s.blur_radius.to_f32_px() > 0.0));
    box_blur || ts_blur || sel_blur || ph_blur
}

fn resolve_element_clip_path_opt(
    rec: &NodeEmitRecord,
    resolved: ResolvedStyle,
    visuals: Option<&PaintVisuals>,
) -> Option<Arc<super::clip_path::ResolvedClipPath>> {
    // 使用等价空布局边距校验非 `border-box` 以外的 `clip-path`（若存在复杂 `clip-path` 直接精确比较）。
    let dummy_layout = taffy::Layout {
        size: taffy::Size {
            width: rec.local_rect.width,
            height: rec.local_rect.height,
        },
        border: taffy::Rect {
            left: (rec.content_box.x - rec.padding[3]).max(0.0),
            right: (rec.local_rect.width - rec.content_box.right() - rec.padding[1]).max(0.0),
            top: (rec.content_box.y - rec.padding[0]).max(0.0),
            bottom: (rec.local_rect.height - rec.content_box.bottom() - rec.padding[2]).max(0.0),
        },
        padding: taffy::Rect {
            top: rec.padding[0],
            right: rec.padding[1],
            bottom: rec.padding[2],
            left: rec.padding[3],
        },
        ..taffy::Layout::new()
    };
    resolve_element_clip_path(rec.local_rect, &dummy_layout, resolved, visuals)
}

#[inline]
fn rect_contains(outer: Rect, inner: Rect) -> bool {
    if inner.width <= 0.0 || inner.height <= 0.0 {
        return true;
    }
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.right() >= inner.right()
        && outer.bottom() >= inner.bottom()
}

#[inline]
fn union_non_empty(a: Rect, b: Rect) -> Rect {
    if a.width <= 0.0 || a.height <= 0.0 {
        b
    } else if b.width <= 0.0 || b.height <= 0.0 {
        a
    } else {
        union_rect(a, b)
    }
}

/// 精确判定全量发射产出的新旧两帧场景是否在无障碍树可观察表面上发生变化。
///
/// 覆盖 `accessibility::build` 从 `Scene` 读取的全部输入：快照 revision、视口、滚动容器、
/// 关闭 overlay 节点集合、各元素的 `(id, is_css_visible, focused)`、非纯装饰元素的 `uia_bounds`，
/// 以及 `DecorationKind::Selection` 与 `DecorationKind::Caret` 装饰几何。
pub(super) fn a11y_surface_changed(
    snapshot: &PresentationSnapshot,
    prev: &Scene,
    next: &Scene,
) -> bool {
    if prev.key.snapshot_revision() != next.key.snapshot_revision()
        || prev.viewport != next.viewport
        || prev.scroll_containers != next.scroll_containers
        || prev.hidden_overlay_nodes != next.hidden_overlay_nodes
        || prev.elements.len() != next.elements.len()
    {
        return true;
    }
    for (a, b_same_idx) in prev.elements.iter().zip(next.elements.iter()) {
        // `accessibility::build` 按快照 DOM 序经 `scene.node(id)` 查询，不依赖 `elements` 绘制序；
        // 当动效（如 `animate-spin` 在 `0% none` 与 `rotate(...)` 间切换）仅改变层叠上下文绘制顺序时，
        // 回退按 `id` 查找即可精确比对而零误报。
        let b = if a.id == b_same_idx.id {
            b_same_idx
        } else if let Some(found) = next.node(a.id) {
            found
        } else {
            return true;
        };
        if a.resolved.is_css_visible() != b.resolved.is_css_visible() || a.focused != b.focused {
            return true;
        }
        if a.uia_bounds != b.uia_bounds
            && !snapshot
                .node(a.id)
                .is_some_and(crate::accessibility::is_decorative_content)
        {
            return true;
        }
    }
    let mut prev_decs = prev.decorations.iter().filter(|d| {
        matches!(
            d.kind(),
            super::DecorationKind::Selection | super::DecorationKind::Caret
        )
    });
    let mut next_decs = next.decorations.iter().filter(|d| {
        matches!(
            d.kind(),
            super::DecorationKind::Selection | super::DecorationKind::Caret
        )
    });
    loop {
        match (prev_decs.next(), next_decs.next()) {
            (None, None) => return false,
            (Some(a), Some(b)) if a == b => continue,
            _ => return true,
        }
    }
}

#[cfg(test)]
mod row_band_tests {
    use super::super::{SceneRowBand, row_window_for};

    fn make_band(top: f32, row_height: f32, total_rows: usize) -> SceneRowBand {
        SceneRowBand {
            key: 1,
            container: None,
            top,
            local_top: top,
            row_height,
            first_row: 0,
            total_rows,
            viewport_height: 700.0,
            offset: 0,
        }
    }

    fn window(band: SceneRowBand) -> Option<(usize, usize)> {
        row_window_for(band)
    }

    #[test]
    fn row_windows_cover_full_and_partial_rows_and_keep_an_anchor() {
        let band = make_band(0.0, 20.0, 100);
        assert_eq!(window(band), Some((0, 35)));
        assert_eq!(
            window(SceneRowBand {
                viewport_height: 20.0,
                ..band
            }),
            Some((0, 1))
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 10,
                viewport_height: 20.0,
                ..band
            }),
            Some((0, 2)),
            "a partial first row and a partial second row stay inside the viewport"
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 100,
                ..band
            }),
            Some((5, 35))
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 5000,
                ..band
            }),
            Some((99, 1)),
            "past the end keeps the last row as an anchor"
        );
        assert_eq!(
            window(SceneRowBand {
                offset: -50,
                viewport_height: 600.0,
                ..band
            }),
            Some((0, 28))
        );
        assert_eq!(window(make_band(0.0, 0.0, 10)), None);
        assert_eq!(window(make_band(0.0, 20.0, 0)), None);
    }

    #[test]
    fn a_nested_band_uses_its_containers_content_origin_and_offset() {
        let band = SceneRowBand {
            key: 2,
            container: None,
            top: 1000.0,
            local_top: 1000.0,
            row_height: 20.0,
            first_row: 10,
            total_rows: 100,
            viewport_height: 200.0,
            offset: 0,
        };
        assert_eq!(
            window(band),
            Some((0, 1)),
            "a band below the container viewport keeps a one-row anchor"
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 1000,
                ..band
            }),
            Some((0, 10)),
            "the container viewport starts at the band"
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 2100,
                ..band
            }),
            Some((55, 10))
        );
        assert_eq!(band.top(), 1000.0);
        assert_eq!(band.viewport_height(), 200.0);
    }
}
