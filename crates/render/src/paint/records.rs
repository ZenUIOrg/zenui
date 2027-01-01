//! 按窗口保留的绘制记录与属性树/展示列表 damage 产出（ADR-0042 / ADR-0077 / ADR-0078）。
//!
//! 场景构建发射三棵正交属性树（[`PropertyTrees`]）与按 CSS 2.2 Appendix E 排好序的
//! [`DisplayList`]；这里与上次成功呈现的基线逐条目比较：
//!
//! - 局部内容相同的元素复用同一个 `Arc<PaintElement>`，不重新构建；
//! - 内容变化、变换变化、裁剪链变化、效果组链变化（不透明度/`clip-path`/隔离）、
//!   可见性翻转（`opacity: 0` 与非零切换）、相对层叠重排或内联滚动条/caret 变化均并入
//!   保守 damage 集合（含非轴对齐与曲面裁剪抗锯齿余量）；
//! - 整客户区回退仅在无法证明局部差异完整时发生：首帧、viewport/scale 变化、调色板变化、
//!   布局全量重建、revision 回退、展示列表结构损坏、重复键或非有限几何矩阵/边界。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::layout::geometry::{Rect, Viewport};
use crate::palette::RenderPalette;
use crate::scene::{
    ClipId, Damage, DisplayItem, DisplayItemKey, DisplayList, DisplayPayload, EffectId,
    ElementPart, PagedItems, PropertyTrees, Scene, ScenePatchManifest, ScrollBlitOp,
    ScrollContainer, ScrollDecoupleRejection, effective_paint_bounds, plan_tier1s_scroll_decouple,
};

/// 一帧待编码的属性树与展示列表；只有成功呈现后才成为已应用状态。
pub(crate) struct PaintFrame {
    pub(crate) property_trees: Arc<PropertyTrees>,
    pub(crate) display_list: DisplayList,
    /// 窗口根的已应用滚动偏移；整页滚动按整个视口计入 damage。
    pub(crate) offset: i32,
    /// 本帧全部滚动容器度量（供 `Tier-1S` 0-LSB 整数物理像素滚动解耦对比）。
    pub(crate) scroll_containers: Arc<Vec<ScrollContainer>>,
    pub(crate) caret_visible: bool,
    /// 场景携带的主题派生调色板；编码与清屏共用这一份。
    pub(crate) palette: RenderPalette,
    viewport: Viewport,
    revision: u64,
    pub(crate) scene_id: u64,
    /// 若本帧经 O(K) 增量清单差分产出，保留原始补丁清单供混合 SDF 规划器复用 O(K) 缓存。
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) patch_manifest: Option<Arc<ScenePatchManifest>>,
    /// 已交由原生硬件合成器独立绘制、本帧主交换链应省略的有序展示项下标列表。
    pub(crate) omitted_items: Arc<[u32]>,
    /// 是否由增量补丁清单产出且保持既有 `by_key` / `order` 拓扑不变（`commit` 时 O(1) 复用）。
    preserved_key_order: bool,
}

impl PaintFrame {
    /// 判断指定展示项下标是否已交由硬件合成器离载而应从主交换链省略。
    #[inline]
    pub(crate) fn is_omitted(&self, item_idx: u32) -> bool {
        !self.omitted_items.is_empty() && self.omitted_items.binary_search(&item_idx).is_ok()
    }
}

fn empty_omitted_arc() -> Arc<[u32]> {
    static EMPTY: std::sync::OnceLock<Arc<[u32]>> = std::sync::OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([] as [u32; 0])))
}

fn normalize_omitted_items(omitted_items: &[u32]) -> Arc<[u32]> {
    if omitted_items.is_empty() {
        return empty_omitted_arc();
    }
    if omitted_items.windows(2).all(|w| w[0] < w[1]) {
        return Arc::from(omitted_items);
    }
    let mut sorted = omitted_items.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    Arc::from(sorted)
}

#[inline]
fn contains_sorted(slice: &[u32], idx: u32) -> bool {
    !slice.is_empty() && slice.binary_search(&idx).is_ok()
}

/// 一次 `prepare` 的计数与 damage（ADR-0042 / ADR-0078）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintStats {
    damage: Damage,
    elements_rebuilt: u64,
    records_compared: u64,
    ops_encoded: u64,
    partial_encode: bool,
    scroll_blitted: bool,
    damaged_elements: u64,
    damage_area: u64,
    full_rebuild: bool,
    glyph_fallbacks: u64,
}

impl PaintStats {
    /// 本帧需要重绘的保守脏矩形集合；空表示画面没有变化。
    pub fn damage(&self) -> &Damage {
        &self.damage
    }

    /// 本帧重建的绘制记录数（元素/伪元素记录含其装饰；滚动条按轴计条）。
    pub fn elements_rebuilt(&self) -> u64 {
        self.elements_rebuilt
    }

    /// 本帧在 `PaintCache::diff` 中实际参与比较的展示记录条数（增量清单命中时为 `K`）。
    pub fn records_compared(&self) -> u64 {
        self.records_compared
    }

    /// 本帧实际编码进绘制汇聚（`PaintSink`）的绘制条目数（含离屏滤镜回贴；局部编码仅计相交项）。
    pub fn ops_encoded(&self) -> u64 {
        self.ops_encoded
    }

    /// 本帧是否走了 damage-closed 局部编码路径（`false` 表示全帧编码）。
    pub fn partial_encode(&self) -> bool {
        self.partial_encode
    }

    /// 本帧是否走了 `Tier-1S` 0-LSB 整数物理像素滚动搬移 + 边缘增量重绘路径。
    pub fn scroll_blitted(&self) -> bool {
        self.scroll_blitted
    }

    /// 与 damage 矩形相交的已发射元素数。
    pub fn damaged_elements(&self) -> u64 {
        self.damaged_elements
    }

    /// damage 矩形并集的面积（逻辑 px²）。
    pub fn damage_area(&self) -> u64 {
        self.damage_area
    }

    /// 本帧是否走了整客户区回退。
    pub fn full_rebuild(&self) -> bool {
        self.full_rebuild
    }

    /// 本帧以替换标记绘制的字形数。
    pub fn glyph_fallbacks(&self) -> u64 {
        self.glyph_fallbacks
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn set_glyph_fallbacks(&mut self, glyph_fallbacks: u64) {
        self.glyph_fallbacks = glyph_fallbacks;
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn set_ops_encoded(&mut self, ops_encoded: u64, partial_encode: bool) {
        self.ops_encoded = ops_encoded;
        self.partial_encode = partial_encode;
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn set_scroll_blitted(&mut self, scroll_blitted: bool) {
        self.scroll_blitted = scroll_blitted;
    }
}

/// 上次成功呈现的绘制记录与呈现环境。
struct Applied {
    property_trees: Arc<PropertyTrees>,
    display_list: DisplayList,
    by_key: HashMap<DisplayItemKey, usize>,
    order: Vec<DisplayItemKey>,
    offset: i32,
    scroll_containers: Arc<Vec<ScrollContainer>>,
    viewport: Viewport,
    palette: RenderPalette,
    caret_visible: bool,
    revision: u64,
    scene_id: u64,
    omitted_items: Arc<[u32]>,
}

/// 每窗口的绘制记录缓存；随窗口建立与释放，设备丢失不改变内容。
///
/// `prepare` 只读取已应用状态：被 `Timeout` / `Occluded` / 设备丢失跳过的帧
/// 不会推进基线，下一次绘制重试同一份 damage。只有 `commit`（成功呈现）
/// 把待编码记录换成已应用记录。
pub struct PaintCache {
    applied: Option<Applied>,
    frame: Option<PaintFrame>,
    stats: PaintStats,
    prepared: Option<(u64, RenderPalette, bool, Arc<[u32]>)>,
}

impl PaintCache {
    /// 空的记录缓存；首次 `prepare` 是整客户区回退。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            applied: None,
            frame: None,
            stats: PaintStats {
                damage: Damage::none(),
                elements_rebuilt: 0,
                records_compared: 0,
                ops_encoded: 0,
                partial_encode: false,
                scroll_blitted: false,
                damaged_elements: 0,
                damage_area: 0,
                full_rebuild: false,
                glyph_fallbacks: 0,
            },
            prepared: None,
        }
    }

    /// 用场景相对已应用记录准备待编码帧，返回 damage 与计数。
    ///
    /// 同一份场景重复调用返回同一结果，不重复重建记录。视图尺寸、场景的
    /// 主题派生调色板、布局全量重建、revision 回退或内部不一致都按整个
    /// 客户区回退。
    pub fn prepare(&mut self, scene: &Scene) -> PaintStats {
        self.prepare_with_omissions(scene, &[])
    }

    /// 用场景与主交换链省略项列表相对已应用记录准备待编码帧，返回 damage 与计数。
    ///
    /// 处于 `omitted_items` 中的展示项已交由原生硬件合成器独立绘制，不会触发主交换链脏区；
    /// 任何刚进入或刚退出 `omitted_items` 的展示项会自动并入保守 damage，确保挂载与卸载零残留。
    pub fn prepare_with_omissions(&mut self, scene: &Scene, omitted_items: &[u32]) -> PaintStats {
        let palette = scene.palette();
        let caret_visible = scene.caret_visible();
        let omitted = normalize_omitted_items(omitted_items);
        if let Some((id, prepared_palette, prepared_caret, ref prepared_omitted)) = self.prepared
            && id == scene.build_id()
            && prepared_palette == palette
            && prepared_caret == caret_visible
            && prepared_omitted.as_ref() == omitted.as_ref()
        {
            return self.stats.clone();
        }
        let stats = self.prepare_inner(scene, palette, Arc::clone(&omitted));
        self.prepared = Some((scene.build_id(), palette, caret_visible, omitted));
        self.stats = stats.clone();
        stats
    }

    /// 最近一次 `prepare` 的计数；尚未准备时为空集合。
    pub fn stats(&self) -> &PaintStats {
        &self.stats
    }

    /// 待编码帧；`prepare` 之后一定存在。
    pub(crate) fn frame(&self) -> Option<&PaintFrame> {
        self.frame.as_ref()
    }

    /// 检查当前待编码帧相对上次已提交基线是否满足 `Tier-1S` 0-LSB 整数物理像素滚动解耦全部门禁。
    pub fn plan_tier1s_scroll(
        &self,
        viewport_phys: (u32, u32),
        target_is_fp16: bool,
    ) -> Result<ScrollBlitOp, ScrollDecoupleRejection> {
        let (Some(applied), Some(frame)) = (self.applied.as_ref(), self.frame.as_ref()) else {
            return Err(ScrollDecoupleRejection::BaselineOrRevisionMismatch);
        };
        if self.stats.full_rebuild
            || applied.viewport != frame.viewport
            || applied.palette != frame.palette
            || applied.caret_visible != frame.caret_visible
            || applied.revision != frame.revision
            || !applied.omitted_items.is_empty()
            || !frame.omitted_items.is_empty()
        {
            return Err(ScrollDecoupleRejection::BaselineOrRevisionMismatch);
        }
        plan_tier1s_scroll_decouple(
            applied.property_trees.as_ref(),
            &applied.display_list,
            &applied.by_key,
            applied.offset,
            &applied.scroll_containers,
            frame.property_trees.as_ref(),
            &frame.display_list,
            frame.offset,
            &frame.scroll_containers,
            frame.viewport,
            viewport_phys,
            frame.palette,
            target_is_fp16,
        )
    }

    /// 成功呈现：待编码帧成为新的已应用基线。
    pub fn commit(&mut self) {
        let Some(frame) = self.frame.take() else {
            return;
        };
        if frame.preserved_key_order
            && let Some(prev) = self.applied.as_mut()
            && prev.order.len() == frame.display_list.items.len()
        {
            prev.property_trees = frame.property_trees;
            prev.display_list = frame.display_list;
            prev.offset = frame.offset;
            prev.scroll_containers = frame.scroll_containers;
            prev.viewport = frame.viewport;
            prev.palette = frame.palette;
            prev.caret_visible = frame.caret_visible;
            prev.revision = frame.revision;
            prev.scene_id = frame.scene_id;
            prev.omitted_items = frame.omitted_items;
            self.prepared = None;
            return;
        }
        let by_key = frame
            .display_list
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| (item.key, idx))
            .collect();
        let order = frame
            .display_list
            .items
            .iter()
            .map(|item| item.key)
            .collect();
        self.applied = Some(Applied {
            property_trees: frame.property_trees,
            display_list: frame.display_list,
            by_key,
            order,
            offset: frame.offset,
            scroll_containers: frame.scroll_containers,
            viewport: frame.viewport,
            palette: frame.palette,
            caret_visible: frame.caret_visible,
            revision: frame.revision,
            scene_id: frame.scene_id,
            omitted_items: frame.omitted_items,
        });
        self.prepared = None;
    }

    /// 丢弃已应用基线；下一次 `prepare` 从整个客户区回退。
    pub fn invalidate(&mut self) {
        self.applied = None;
        self.frame = None;
        self.prepared = None;
        self.stats = PaintStats {
            damage: Damage::none(),
            elements_rebuilt: 0,
            records_compared: 0,
            ops_encoded: 0,
            partial_encode: false,
            scroll_blitted: false,
            damaged_elements: 0,
            damage_area: 0,
            full_rebuild: false,
            glyph_fallbacks: 0,
        };
    }

    fn prepare_inner(
        &mut self,
        scene: &Scene,
        palette: RenderPalette,
        omitted_items: Arc<[u32]>,
    ) -> PaintStats {
        let viewport = scene.viewport();
        let offset = scene.scroll_offset();
        let scroll_containers = Arc::clone(scene.scroll_containers_arc());
        let caret_visible = scene.caret_visible();
        let pt_arc = scene.property_trees_arc();
        let pt = pt_arc.as_ref();
        let dl = scene.display_list();
        let revision = scene.cache_key().snapshot_revision();

        // 同一份已提交场景的重复准备（如 WM_PAINT 暴露、纯 caret 闪烁或合成器离载切换）：
        // 复用既有属性树、展示列表与 `by_key`/`order` 索引。
        if let Some(applied) = &self.applied
            && applied.scene_id == scene.build_id()
            && applied.viewport == viewport
            && applied.palette == palette
            && applied.offset == offset
        {
            let mut damage = Damage::none();
            let mut any_omission_delta = false;
            if applied.caret_visible != caret_visible {
                for rect in caret_rects(
                    &applied.display_list.items,
                    applied.property_trees.as_ref(),
                    true,
                ) {
                    damage.push(&rect, viewport);
                }
            }
            if applied.omitted_items.as_ref() != omitted_items.as_ref() {
                any_omission_delta = true;
                for &idx in applied.omitted_items.iter() {
                    if !contains_sorted(&omitted_items, idx)
                        && let Some(item) = applied.display_list.items.get(idx as usize)
                        && !applied
                            .property_trees
                            .effects
                            .is_effectively_invisible(item.effect_id)
                    {
                        damage.push(
                            &effective_paint_bounds(applied.property_trees.as_ref(), item),
                            viewport,
                        );
                    }
                }
                for &idx in omitted_items.iter() {
                    if !contains_sorted(&applied.omitted_items, idx)
                        && let Some(item) = applied.display_list.items.get(idx as usize)
                        && !applied
                            .property_trees
                            .effects
                            .is_effectively_invisible(item.effect_id)
                    {
                        damage.push(
                            &effective_paint_bounds(applied.property_trees.as_ref(), item),
                            viewport,
                        );
                    }
                }
            }
            if applied.caret_visible != caret_visible || any_omission_delta {
                expand_backdrop_damage(
                    applied.property_trees.as_ref(),
                    &applied.display_list,
                    viewport,
                    &mut damage,
                );
            }
            let damaged = damaged_elements_via_grid(scene, &damage);
            let damage_area = damage.area();
            self.frame = Some(PaintFrame {
                property_trees: Arc::clone(&applied.property_trees),
                display_list: applied.display_list.clone(),
                offset,
                scroll_containers,
                viewport,
                palette,
                caret_visible,
                revision,
                scene_id: scene.build_id(),
                patch_manifest: None,
                omitted_items,
                preserved_key_order: true,
            });
            return PaintStats {
                damage,
                elements_rebuilt: 0,
                records_compared: 0,
                ops_encoded: 0,
                partial_encode: false,
                scroll_blitted: false,
                damaged_elements: damaged,
                damage_area,
                full_rebuild: false,
                glyph_fallbacks: 0,
            };
        }

        // O(K) 增量清单快路径：上一帧已提交场景恰好是本次增量补丁的基线，且无全局切换。
        if let Some(applied) = &self.applied
            && let Some(manifest) = scene.patch_manifest()
            && applied.scene_id == manifest.base_scene_id
            && scene.layout_stats().full_rebuilds() == 0
            && applied.viewport == viewport
            && applied.palette == palette
            && applied.offset == offset
            && applied.caret_visible == caret_visible
            && revision >= applied.revision
            && dl.items.len() == applied.display_list.items.len()
            && dl.items.len() >= scene.visible_count()
            && dl.is_well_formed()
            && !patched_items_have_non_finite_geometry(manifest, &dl.items, pt)
        {
            let omissions_unchanged = applied.omitted_items.as_ref() == omitted_items.as_ref();
            let (damage, next_dl, rebuilt, compared) =
                self.diff_incremental(applied, viewport, pt, dl, manifest, &omitted_items);
            let damaged = damaged_elements_via_grid(scene, &damage);
            let damage_area = damage.area();
            let stats = PaintStats {
                damage,
                elements_rebuilt: rebuilt,
                records_compared: compared,
                ops_encoded: 0,
                partial_encode: false,
                scroll_blitted: false,
                damaged_elements: damaged,
                damage_area,
                full_rebuild: false,
                glyph_fallbacks: 0,
            };
            self.frame = Some(PaintFrame {
                property_trees: Arc::clone(pt_arc),
                display_list: next_dl,
                offset,
                scroll_containers,
                caret_visible,
                viewport,
                palette,
                revision,
                scene_id: scene.build_id(),
                patch_manifest: omissions_unchanged
                    .then(|| scene.patch_manifest_arc().map(Arc::clone))
                    .flatten(),
                omitted_items,
                preserved_key_order: true,
            });
            return stats;
        }

        let mut full = match &self.applied {
            None => true,
            Some(applied) => {
                applied.viewport != viewport
                    || applied.palette != palette
                    || revision < applied.revision
            }
        };
        full = full
            || scene.layout_stats().full_rebuilds() > 0
            || !dl.is_well_formed()
            || dl.items.len() < scene.visible_count()
            || duplicate_keys(&dl.items)
            || has_non_finite_geometry(&dl.items, pt);
        let (damage, next_dl, rebuilt, compared) = if full {
            let count = dl.items.len() as u64;
            (Damage::full(viewport), dl.clone(), count, count)
        } else {
            let (d, built, r) = self.diff(viewport, offset, caret_visible, pt, dl, &omitted_items);
            (d, built, r, dl.items.len() as u64)
        };
        let damaged_elements = if full {
            damaged_elements_full(scene, &damage)
        } else {
            damaged_elements_via_grid(scene, &damage)
        };
        let damage_area = damage.area();
        let stats = PaintStats {
            damage,
            elements_rebuilt: rebuilt,
            records_compared: compared,
            ops_encoded: 0,
            partial_encode: false,
            scroll_blitted: false,
            damaged_elements,
            damage_area,
            full_rebuild: full,
            glyph_fallbacks: 0,
        };
        self.frame = Some(PaintFrame {
            property_trees: Arc::clone(pt_arc),
            display_list: next_dl,
            offset,
            scroll_containers,
            caret_visible,
            viewport,
            palette,
            revision,
            scene_id: scene.build_id(),
            patch_manifest: None,
            omitted_items,
            preserved_key_order: false,
        });
        stats
    }

    /// 基于 `ScenePatchManifest` 的严格 O(K) 增量记录差分（不扫描未变化条目，不建 `HashSet`）。
    fn diff_incremental(
        &self,
        applied: &Applied,
        viewport: Viewport,
        next_pt: &PropertyTrees,
        next_dl: &DisplayList,
        manifest: &ScenePatchManifest,
        next_omitted: &[u32],
    ) -> (Damage, DisplayList, u64, u64) {
        let prev_pt = applied.property_trees.as_ref();
        let prev_items = &applied.display_list.items;
        let prev_omitted = &applied.omitted_items;
        let mut damage = Damage::none();
        let mut rebuilt = 0_u64;
        let compared = manifest.patched_items.len() as u64;
        let mut items = next_dl.items.clone();

        for patch in &manifest.patched_items {
            let idx_u32 = patch.item_idx;
            let idx = idx_u32 as usize;
            let prev = &prev_items[idx];
            let next = &next_dl.items[idx];
            debug_assert_eq!(prev.key, next.key);

            let (reused_payload, content_changed) = match (&next.payload, &prev.payload) {
                (
                    DisplayPayload::Element {
                        element: next_el,
                        part,
                    },
                    DisplayPayload::Element {
                        element: prev_el, ..
                    },
                ) if Arc::ptr_eq(prev_el, next_el) || *prev_el == *next_el => (
                    Some(DisplayPayload::Element {
                        element: Arc::clone(prev_el),
                        part: *part,
                    }),
                    false,
                ),
                (DisplayPayload::Scrollbar(nb), DisplayPayload::Scrollbar(pb)) if nb == pb => {
                    (None, false)
                }
                _ => {
                    rebuilt += 1;
                    (None, true)
                }
            };
            if let Some(payload) = reused_payload {
                let mut reused = next.clone();
                reused.payload = payload;
                items.set(idx, reused);
            }

            let prev_vis = !prev_pt.effects.is_effectively_invisible(prev.effect_id)
                && !contains_sorted(prev_omitted, idx_u32);
            let next_vis = !next_pt.effects.is_effectively_invisible(next.effect_id)
                && !contains_sorted(next_omitted, idx_u32);
            if !prev_vis && !next_vis {
                continue;
            }
            if prev_vis != next_vis {
                if prev_vis {
                    damage.push(&patch.old_effective_bounds, viewport);
                }
                if next_vis {
                    damage.push(&patch.new_effective_bounds, viewport);
                }
            } else {
                let transform_changed = prev_pt
                    .transforms
                    .world_with_offset(prev.transform_id, prev.local_offset)
                    != next_pt
                        .transforms
                        .world_with_offset(next.transform_id, next.local_offset);
                let clip_changed = !clip_chain_eq(prev_pt, prev.clip_id, next_pt, next.clip_id);
                let effect_changed =
                    !effect_chain_eq(prev_pt, prev.effect_id, next_pt, next.effect_id);
                if content_changed || transform_changed || clip_changed || effect_changed {
                    damage.push(&patch.old_effective_bounds, viewport);
                    damage.push(&patch.new_effective_bounds, viewport);
                }
            }
        }

        // 补入未出现在 `patched_items` 中但进入或退出 `omitted_items` 的项的脏区。
        if prev_omitted.as_ref() != next_omitted {
            for &idx_u32 in prev_omitted.iter() {
                if !contains_sorted(next_omitted, idx_u32)
                    && let Some(item) = next_dl.items.get(idx_u32 as usize)
                    && !next_pt.effects.is_effectively_invisible(item.effect_id)
                {
                    damage.push(&effective_paint_bounds(next_pt, item), viewport);
                }
            }
            for &idx_u32 in next_omitted.iter() {
                if !contains_sorted(prev_omitted, idx_u32)
                    && let Some(item) = prev_items.get(idx_u32 as usize)
                    && !prev_pt.effects.is_effectively_invisible(item.effect_id)
                {
                    damage.push(&effective_paint_bounds(prev_pt, item), viewport);
                }
            }
        }

        expand_backdrop_damage(next_pt, next_dl, viewport, &mut damage);

        let built = DisplayList {
            items,
            chunks: Arc::clone(&next_dl.chunks),
            effect_spans: Arc::clone(&next_dl.effect_spans),
            image_item_indices: Arc::clone(&next_dl.image_item_indices),
            filtered_span_indices: Arc::clone(&next_dl.filtered_span_indices),
            backdrop_span_indices: Arc::clone(&next_dl.backdrop_span_indices),
            effect_to_span: Arc::clone(&next_dl.effect_to_span),
            spatial_grid: Arc::clone(&next_dl.spatial_grid),
            well_formed: next_dl.well_formed,
        };
        (damage, built, rebuilt, compared)
    }

    /// 逐条目比较已应用属性树/展示列表与本次发射，复用未变化载荷并产出保守 damage。
    fn diff(
        &self,
        viewport: Viewport,
        offset: i32,
        caret_visible: bool,
        next_pt: &PropertyTrees,
        next_dl: &DisplayList,
        next_omitted: &[u32],
    ) -> (Damage, DisplayList, u64) {
        let applied = self
            .applied
            .as_ref()
            .expect("the caller checked the baseline");
        let prev_pt = applied.property_trees.as_ref();
        let prev_items = &applied.display_list.items;
        let prev_omitted = &applied.omitted_items;
        let mut damage = Damage::none();
        if applied.offset != offset {
            damage.absorb(&Damage::full(viewport), viewport);
        }

        let mut items = PagedItems::new();
        let mut rebuilt = 0_u64;
        let mut current_keys: HashSet<DisplayItemKey> = HashSet::with_capacity(next_dl.items.len());
        let mut clip_eq_memo: HashMap<(ClipId, ClipId), bool> = HashMap::new();
        let mut effect_eq_memo: HashMap<(EffectId, EffectId), bool> = HashMap::new();

        for (next_idx, next) in next_dl.items.iter().enumerate() {
            current_keys.insert(next.key);
            let prev_entry = applied.by_key.get(&next.key).copied();
            let prev = prev_entry.map(|idx| &prev_items[idx]);
            let (payload, content_changed) = match (&next.payload, prev.map(|p| &p.payload)) {
                (
                    DisplayPayload::Element {
                        element: next_el,
                        part,
                    },
                    Some(DisplayPayload::Element {
                        element: prev_el, ..
                    }),
                ) if Arc::ptr_eq(prev_el, next_el) || *prev_el == *next_el => (
                    DisplayPayload::Element {
                        element: Arc::clone(prev_el),
                        part: *part,
                    },
                    false,
                ),
                (DisplayPayload::Scrollbar(nb), Some(DisplayPayload::Scrollbar(pb)))
                    if nb == pb =>
                {
                    (DisplayPayload::Scrollbar(pb.clone()), false)
                }
                _ => {
                    rebuilt += 1;
                    (next.payload.clone(), true)
                }
            };

            let next_vis = !next_pt.effects.is_effectively_invisible(next.effect_id)
                && !contains_sorted(next_omitted, next_idx as u32);
            match prev {
                None => {
                    if next_vis {
                        damage.push(&effective_paint_bounds(next_pt, next), viewport);
                    }
                }
                Some(prev) => {
                    let prev_idx = prev_entry.expect("prev exists");
                    let prev_vis = !prev_pt.effects.is_effectively_invisible(prev.effect_id)
                        && !contains_sorted(prev_omitted, prev_idx as u32);
                    if !prev_vis && !next_vis {
                        // 始终不可见或始终交由硬件合成器省略：不产出主交换链 damage。
                    } else if prev_vis != next_vis {
                        if prev_vis {
                            damage.push(&effective_paint_bounds(prev_pt, prev), viewport);
                        }
                        if next_vis {
                            damage.push(&effective_paint_bounds(next_pt, next), viewport);
                        }
                    } else {
                        let transform_changed = prev_pt
                            .transforms
                            .world_with_offset(prev.transform_id, prev.local_offset)
                            != next_pt
                                .transforms
                                .world_with_offset(next.transform_id, next.local_offset);
                        let clip_changed = !*clip_eq_memo
                            .entry((prev.clip_id, next.clip_id))
                            .or_insert_with(|| {
                                clip_chain_eq(prev_pt, prev.clip_id, next_pt, next.clip_id)
                            });
                        let effect_changed = !*effect_eq_memo
                            .entry((prev.effect_id, next.effect_id))
                            .or_insert_with(|| {
                                effect_chain_eq(prev_pt, prev.effect_id, next_pt, next.effect_id)
                            });
                        if content_changed || transform_changed || clip_changed || effect_changed {
                            damage.push(&effective_paint_bounds(prev_pt, prev), viewport);
                            damage.push(&effective_paint_bounds(next_pt, next), viewport);
                        }
                    }
                }
            }

            items.push(DisplayItem {
                key: next.key,
                owner_id: next.owner_id,
                scene_element_idx: next.scene_element_idx,
                transform_id: next.transform_id,
                clip_id: next.clip_id,
                effect_id: next.effect_id,
                local_offset: next.local_offset,
                world_paint_bounds: next.world_paint_bounds,
                has_filter_op: next.has_filter_op,
                payload,
            });
        }

        // 消失的条目（元素、伪元素、拆分前景或滚动条）留下需要清除的旧像素。
        let mut removed_scrollbar = false;
        for &key in &applied.order {
            if !current_keys.contains(&key)
                && let Some(&idx) = applied.by_key.get(&key)
            {
                let prev = &prev_items[idx];
                if !prev_pt.effects.is_effectively_invisible(prev.effect_id)
                    && !contains_sorted(prev_omitted, idx as u32)
                {
                    damage.push(&effective_paint_bounds(prev_pt, prev), viewport);
                }
                if matches!(key, DisplayItemKey::Scrollbar(_, _)) {
                    removed_scrollbar = true;
                }
            }
        }
        if removed_scrollbar {
            rebuilt += 1;
        }

        // 仅在共同存活键的相对绘制顺序发生反转（如 `z-index` 重排）时并入重排双方边界，
        // 避免无关插入/移除导致全表误标脏。
        let common_prev: Vec<DisplayItemKey> = applied
            .order
            .iter()
            .copied()
            .filter(|k| current_keys.contains(k))
            .collect();
        let common_next: Vec<DisplayItemKey> = items
            .iter()
            .map(|item| item.key)
            .filter(|k| applied.by_key.contains_key(k))
            .collect();
        if common_prev != common_next {
            let next_by_key: HashMap<DisplayItemKey, usize> = items
                .iter()
                .enumerate()
                .map(|(idx, item)| (item.key, idx))
                .collect();
            for (p_key, n_key) in common_prev.iter().zip(common_next.iter()) {
                if p_key != n_key {
                    for &k in &[p_key, n_key] {
                        if let Some(&pi) = applied.by_key.get(k) {
                            let prev = &prev_items[pi];
                            if !prev_pt.effects.is_effectively_invisible(prev.effect_id)
                                && !contains_sorted(prev_omitted, pi as u32)
                            {
                                damage.push(&effective_paint_bounds(prev_pt, prev), viewport);
                            }
                        }
                        if let Some(&ni) = next_by_key.get(k) {
                            let next = &items[ni];
                            if !next_pt.effects.is_effectively_invisible(next.effect_id)
                                && !contains_sorted(next_omitted, ni as u32)
                            {
                                damage.push(&effective_paint_bounds(next_pt, next), viewport);
                            }
                        }
                    }
                }
            }
        }

        // caret 闪烁只影响可见 caret 世界边界；记录内容不因闪烁重建。
        if applied.caret_visible != caret_visible {
            let mut caret_damage = Damage::none();
            for rect in caret_rects(prev_items, prev_pt, applied.caret_visible)
                .into_iter()
                .chain(caret_rects(&items, next_pt, caret_visible))
            {
                caret_damage.push(&rect, viewport);
            }
            damage.absorb(&caret_damage, viewport);
        }

        expand_backdrop_damage(next_pt, next_dl, viewport, &mut damage);

        let built = DisplayList {
            items,
            chunks: Arc::clone(&next_dl.chunks),
            effect_spans: Arc::clone(&next_dl.effect_spans),
            image_item_indices: Arc::clone(&next_dl.image_item_indices),
            filtered_span_indices: Arc::clone(&next_dl.filtered_span_indices),
            backdrop_span_indices: Arc::clone(&next_dl.backdrop_span_indices),
            effect_to_span: Arc::clone(&next_dl.effect_to_span),
            spatial_grid: Arc::clone(&next_dl.spatial_grid),
            well_formed: next_dl.well_formed,
        };
        (damage, built, rebuilt)
    }
}

impl Default for PaintCache {
    fn default() -> Self {
        Self::new()
    }
}

fn clip_chain_eq(
    prev_pt: &PropertyTrees,
    mut prev_id: ClipId,
    next_pt: &PropertyTrees,
    mut next_id: ClipId,
) -> bool {
    loop {
        if prev_id == ClipId::ROOT && next_id == ClipId::ROOT {
            return true;
        }
        if prev_id == ClipId::ROOT || next_id == ClipId::ROOT {
            return false;
        }
        let pn = prev_pt.clips.get(prev_id);
        let nn = next_pt.clips.get(next_id);
        if pn.is_clip_path != nn.is_clip_path || pn.shape != nn.shape {
            return false;
        }
        let pw = prev_pt
            .transforms
            .world_with_offset(pn.transform_id, pn.local_offset);
        let nw = next_pt
            .transforms
            .world_with_offset(nn.transform_id, nn.local_offset);
        if pw != nw {
            return false;
        }
        match (pn.parent, nn.parent) {
            (Some(pp), Some(np)) => {
                prev_id = pp;
                next_id = np;
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

fn effect_chain_eq(
    prev_pt: &PropertyTrees,
    mut prev_id: EffectId,
    next_pt: &PropertyTrees,
    mut next_id: EffectId,
) -> bool {
    loop {
        if prev_id == EffectId::ROOT && next_id == EffectId::ROOT {
            return true;
        }
        if prev_id == EffectId::ROOT || next_id == EffectId::ROOT {
            return false;
        }
        let pn = prev_pt.effects.get(prev_id);
        let nn = next_pt.effects.get(next_id);
        if pn.group_key != nn.group_key
            || pn.opacity != nn.opacity
            || pn.isolation != nn.isolation
            || pn.is_backdrop_root != nn.is_backdrop_root
            || pn.mix_blend_mode != nn.mix_blend_mode
            || pn.filter_ops != nn.filter_ops
            || pn.backdrop_filter != nn.backdrop_filter
            || pn.mask != nn.mask
            || pn.needs_gpu_layer() != nn.needs_gpu_layer()
            || pn.clip_path != nn.clip_path
        {
            return false;
        }
        if pn.clip_path.is_some()
            || pn.needs_gpu_layer()
            || pn.has_active_filter()
            || pn.has_active_backdrop_filter()
            || pn.has_active_mask()
            || pn.mix_blend_mode != zenui_style::cascade::BlendModeVal::Normal
        {
            let pw = prev_pt
                .transforms
                .world_with_offset(pn.transform_id, pn.local_offset);
            let nw = next_pt
                .transforms
                .world_with_offset(nn.transform_id, nn.local_offset);
            if pw != nw {
                return false;
            }
        }
        match (pn.parent, nn.parent) {
            (Some(pp), Some(np)) => {
                prev_id = pp;
                next_id = np;
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// 已应用或待编码展示列表里可见 caret 的世界坐标矩形（已跳过不可见效果组并按裁剪 AABB 约束）。
fn caret_rects(items: &PagedItems, pt: &PropertyTrees, visible: bool) -> Vec<Rect> {
    if !visible {
        return Vec::new();
    }
    items
        .iter()
        .filter_map(|item| {
            let DisplayPayload::Element { element, part } = &item.payload else {
                return None;
            };
            if *part == ElementPart::BackdropOnly {
                return None;
            }
            let caret = element.caret?;
            if pt.effects.is_effectively_invisible(item.effect_id) {
                return None;
            }
            let world = pt
                .transforms
                .world_with_offset(item.transform_id, item.local_offset);
            let mapped = world.map_rect(caret);
            // 像素吸附最多引入半像素物理偏移，damage 至少留出 1px 逻辑余量避免局部呈现残留边缘。
            let aa = world.world_aa_margin().max(1.0);
            let inflated = Rect::new(
                mapped.x - aa,
                mapped.y - aa,
                mapped.width + 2.0 * aa,
                mapped.height + 2.0 * aa,
            );
            Some(pt.propagate_rect_through_effects(
                inflated,
                item.clip_id,
                item.effect_id,
                true,
                true,
            ))
        })
        .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
        .collect()
}

fn duplicate_keys(items: &PagedItems) -> bool {
    let mut seen = HashSet::with_capacity(items.len());
    !items.iter().all(|item| seen.insert(item.key))
}

fn rect_is_finite(r: Rect) -> bool {
    r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite()
}

fn item_has_non_finite_geometry(item: &DisplayItem, pt: &PropertyTrees) -> bool {
    if !(rect_is_finite(item.world_paint_bounds)
        && item.local_offset.x.is_finite()
        && item.local_offset.y.is_finite()
        && pt.transforms.get(item.transform_id).world.is_finite())
    {
        return true;
    }
    let mut cid = Some(item.clip_id);
    while let Some(id) = cid {
        let cn = pt.clips.get(id);
        if !(rect_is_finite(cn.world_aabb)
            && rect_is_finite(cn.shape.local_bounds())
            && cn.local_offset.x.is_finite()
            && cn.local_offset.y.is_finite()
            && pt.transforms.get(cn.transform_id).world.is_finite())
        {
            return true;
        }
        cid = cn.parent;
    }
    let mut eid = Some(item.effect_id);
    while let Some(id) = eid {
        let en = pt.effects.get(id);
        if !(en.opacity.is_finite()
            && en.filter_outset.iter().all(|v| v.is_finite())
            && en.world_filter_outset.iter().all(|v| v.is_finite())
            && en.backdrop_filter.as_deref().is_none_or(|bf| {
                rect_is_finite(bf.border_rect)
                    && bf.input_outset.iter().all(|v| v.is_finite())
                    && bf.world_input_outset.iter().all(|v| v.is_finite())
            })
            && en
                .mask
                .as_deref()
                .is_none_or(|m| rect_is_finite(m.border_rect))
            && rect_is_finite(en.subtree_world_bounds)
            && en.local_offset.x.is_finite()
            && en.local_offset.y.is_finite()
            && pt.transforms.get(en.transform_id).world.is_finite())
        {
            return true;
        }
        eid = en.parent;
    }
    false
}

fn patched_items_have_non_finite_geometry(
    manifest: &ScenePatchManifest,
    items: &PagedItems,
    pt: &PropertyTrees,
) -> bool {
    manifest.patched_items.iter().any(|p| {
        let idx = p.item_idx as usize;
        items
            .get(idx)
            .is_none_or(|item| item_has_non_finite_geometry(item, pt))
    })
}

fn has_non_finite_geometry(items: &PagedItems, pt: &PropertyTrees) -> bool {
    items
        .iter()
        .any(|item| item_has_non_finite_geometry(item, pt))
}

/// 按绘制顺序对活跃 `backdrop-filter` 效果组执行传递性 damage 外扩：
/// 任一底层像素脏区落入 `B` 的反向采样输入域（边框盒按 `world_input_outset` 外扩）时，
/// 将 `B` 的可见边框盒并入 `damage`，再依次向下游叠加的 `backdrop-filter` 传播。
fn expand_backdrop_damage(
    pt: &PropertyTrees,
    dl: &DisplayList,
    viewport: Viewport,
    damage: &mut Damage,
) {
    if damage.is_empty() || damage.is_full() || dl.backdrop_span_indices.is_empty() {
        return;
    }
    for &span_idx in dl.backdrop_span_indices.iter() {
        let span = dl.effect_spans[span_idx as usize];
        let eff = pt.effects.get(span.effect_id);
        let Some(bf) = eff.backdrop_filter.as_deref() else {
            continue;
        };
        let world = pt
            .transforms
            .world_with_offset(eff.transform_id, eff.local_offset);
        let border_world = world.map_rect(bf.border_rect);
        if border_world.width <= 0.0 || border_world.height <= 0.0 {
            continue;
        }
        let aa = world.world_aa_margin() + 1.0;
        let [wl, wt, wr, wb] = bf.world_input_outset;
        let input_world = Rect::new(
            border_world.x - wl - aa,
            border_world.y - wt - aa,
            border_world.width + wl + wr + 2.0 * aa,
            border_world.height + wt + wb + 2.0 * aa,
        );
        if !damage.intersects(input_world) {
            continue;
        }
        let inflated = Rect::new(
            border_world.x - aa,
            border_world.y - aa,
            border_world.width + 2.0 * aa,
            border_world.height + 2.0 * aa,
        );
        let visible =
            pt.propagate_rect_through_effects(inflated, eff.clip_id, span.effect_id, true, true);
        if visible.width > 0.0 && visible.height > 0.0 {
            damage.push(&visible, viewport);
        }
    }
}

fn damaged_elements_full(scene: &Scene, damage: &Damage) -> u64 {
    if damage.is_empty() {
        return 0;
    }
    scene
        .elements()
        .iter()
        .filter(|element| damage.intersects(element.uia_bounds()))
        .count() as u64
}

/// 经 2D 空间网格 O(K) 统计与 damage 矩形相交的活跃元素数，避免每次悬停线性扫描全量 `elements`。
fn damaged_elements_via_grid(scene: &Scene, damage: &Damage) -> u64 {
    if damage.is_empty() {
        return 0;
    }
    let dl = scene.display_list();
    let live_len = scene.live_display_item_count().min(dl.items.len());
    let mut candidates = Vec::new();
    dl.spatial_grid
        .query_rects(damage.rects(), live_len, &mut candidates);
    let mut element_indices: Vec<u32> = Vec::with_capacity(candidates.len());
    let elements = scene.elements();
    for item_idx in candidates {
        if let Some(el_idx) = dl.items[item_idx as usize].scene_element_idx
            && let Some(el) = elements.get(el_idx as usize)
            && damage.intersects(el.uia_bounds())
        {
            element_indices.push(el_idx);
        }
    }
    element_indices.sort_unstable();
    element_indices.dedup();
    element_indices.len() as u64
}
