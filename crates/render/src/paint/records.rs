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

use crate::gpu::RenderPalette;
use crate::layout::geometry::{Rect, Viewport};
use crate::scene::{
    ClipId, Damage, DisplayItem, DisplayItemKey, DisplayList, DisplayPayload, EffectId,
    ElementPart, PropertyTrees, Scene,
};

/// 一帧待编码的属性树与展示列表；只有成功呈现后才成为已应用状态。
pub(crate) struct PaintFrame {
    pub(crate) property_trees: PropertyTrees,
    pub(crate) display_list: DisplayList,
    /// 窗口根的已应用滚动偏移；整页滚动按整个视口计入 damage。
    pub(crate) offset: i32,
    pub(crate) caret_visible: bool,
    /// 场景携带的主题派生调色板；编码与清屏共用这一份。
    pub(crate) palette: RenderPalette,
    viewport: Viewport,
    revision: u64,
}

/// 一次 `prepare` 的计数与 damage（ADR-0042）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintStats {
    damage: Damage,
    elements_rebuilt: u64,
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

    pub(crate) fn set_glyph_fallbacks(&mut self, glyph_fallbacks: u64) {
        self.glyph_fallbacks = glyph_fallbacks;
    }
}

/// 上次成功呈现的绘制记录与呈现环境。
struct Applied {
    property_trees: PropertyTrees,
    display_list: DisplayList,
    by_key: HashMap<DisplayItemKey, usize>,
    order: Vec<DisplayItemKey>,
    offset: i32,
    viewport: Viewport,
    palette: RenderPalette,
    caret_visible: bool,
    revision: u64,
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
    prepared: Option<(u64, RenderPalette)>,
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
        let palette = scene.palette();
        if let Some((id, prepared_palette)) = self.prepared
            && id == scene.build_id()
            && prepared_palette == palette
        {
            return self.stats.clone();
        }
        let stats = self.prepare_inner(scene, palette);
        self.prepared = Some((scene.build_id(), palette));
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

    /// 成功呈现：待编码帧成为新的已应用基线。
    pub fn commit(&mut self) {
        let Some(frame) = self.frame.take() else {
            return;
        };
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
            viewport: frame.viewport,
            palette: frame.palette,
            caret_visible: frame.caret_visible,
            revision: frame.revision,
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
            damaged_elements: 0,
            damage_area: 0,
            full_rebuild: false,
            glyph_fallbacks: 0,
        };
    }

    fn prepare_inner(&mut self, scene: &Scene, palette: RenderPalette) -> PaintStats {
        let viewport = scene.viewport();
        let offset = scene.scroll_offset();
        let caret_visible = scene.caret_visible();
        let pt = scene.property_trees();
        let dl = scene.display_list();
        let revision = scene.cache_key().snapshot_revision();
        let mut full = self.applied.is_none()
            || scene.layout_stats().full_rebuilds() > 0
            || !dl.is_well_formed()
            || dl.items.len() < scene.visible_count()
            || duplicate_keys(&dl.items)
            || has_non_finite_geometry(&dl.items, pt);
        if let Some(applied) = &self.applied {
            full |= applied.viewport != viewport
                || applied.palette != palette
                || revision < applied.revision;
        }
        let (damage, next_dl, rebuilt) = if full {
            let rebuilt = dl.items.len() as u64;
            (Damage::full(viewport), dl.clone(), rebuilt)
        } else {
            self.diff(viewport, offset, caret_visible, pt, dl)
        };
        let damaged_elements = damaged_elements(scene, &damage);
        let damage_area = damage.area();
        let stats = PaintStats {
            damage,
            elements_rebuilt: rebuilt,
            damaged_elements,
            damage_area,
            full_rebuild: full,
            glyph_fallbacks: 0,
        };
        self.frame = Some(PaintFrame {
            property_trees: pt.clone(),
            display_list: next_dl,
            offset,
            caret_visible,
            viewport,
            palette,
            revision,
        });
        stats
    }

    /// 逐条目比较已应用属性树/展示列表与本次发射，复用未变化载荷并产出保守 damage。
    fn diff(
        &self,
        viewport: Viewport,
        offset: i32,
        caret_visible: bool,
        next_pt: &PropertyTrees,
        next_dl: &DisplayList,
    ) -> (Damage, DisplayList, u64) {
        let applied = self
            .applied
            .as_ref()
            .expect("the caller checked the baseline");
        let prev_pt = &applied.property_trees;
        let prev_items = &applied.display_list.items;
        let mut damage = Damage::none();
        if applied.offset != offset {
            damage.absorb(&Damage::full(viewport), viewport);
        }

        let mut items = Vec::with_capacity(next_dl.items.len());
        let mut rebuilt = 0_u64;
        let mut current_keys: HashSet<DisplayItemKey> = HashSet::with_capacity(next_dl.items.len());

        for next in &next_dl.items {
            current_keys.insert(next.key);
            let prev = applied.by_key.get(&next.key).map(|&idx| &prev_items[idx]);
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
                    (DisplayPayload::Scrollbar(*nb), false)
                }
                _ => {
                    rebuilt += 1;
                    (next.payload.clone(), true)
                }
            };

            let next_vis = !next_pt.effects.is_effectively_invisible(next.effect_id);
            match prev {
                None => {
                    if next_vis {
                        damage.push(&effective_paint_bounds(next_pt, next), viewport);
                    }
                }
                Some(prev) => {
                    let prev_vis = !prev_pt.effects.is_effectively_invisible(prev.effect_id);
                    if !prev_vis && !next_vis {
                        // 始终位于 `opacity: 0` 或空 `clip-path` 子树内：不产出可见 damage。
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
                        let clip_changed =
                            !clip_chain_eq(prev_pt, prev.clip_id, next_pt, next.clip_id);
                        let effect_changed =
                            !effect_chain_eq(prev_pt, prev.effect_id, next_pt, next.effect_id);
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
                if !prev_pt.effects.is_effectively_invisible(prev.effect_id) {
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
                            if !prev_pt.effects.is_effectively_invisible(prev.effect_id) {
                                damage.push(&effective_paint_bounds(prev_pt, prev), viewport);
                            }
                        }
                        if let Some(&ni) = next_by_key.get(k) {
                            let next = &items[ni];
                            if !next_pt.effects.is_effectively_invisible(next.effect_id) {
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

        let built = DisplayList {
            items,
            chunks: next_dl.chunks.clone(),
            effect_spans: next_dl.effect_spans.clone(),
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

/// 沿条目所属效果组祖先链向外展开四向滤镜外扩并约束到各级祖先裁剪，得到可用于保守 damage 的最终屏幕边界。
fn effective_paint_bounds(pt: &PropertyTrees, item: &DisplayItem) -> Rect {
    // 快路径：祖先链上无活跃 CSS `filter` 时直接返回条目已裁剪世界边界。
    let mut has_filter_ancestor = false;
    {
        let mut check = item.effect_id;
        while check != EffectId::ROOT {
            let eff = pt.effects.get(check);
            if eff.has_active_filter() {
                has_filter_ancestor = true;
                break;
            }
            match eff.parent {
                Some(p) => check = p,
                None => break,
            }
        }
    }
    if !has_filter_ancestor {
        return item.world_paint_bounds;
    }

    // 存在活跃滤镜祖先时从未裁剪的本地墨迹范围出发展开滤镜外扩，再按滤镜之后的自身 `clip-path` 与祖先裁剪求交，
    // 确保屏幕外元素通过 `drop-shadow`/`blur` 投射进视口的脏区不会被提前裁空。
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
    let mut eid = item.effect_id;
    while eid != EffectId::ROOT {
        let eff = pt.effects.get(eid);
        let [wl, wt, wr, wb] = eff.world_filter_outset;
        if wl > 0.0 || wt > 0.0 || wr > 0.0 || wb > 0.0 {
            rect = Rect::new(
                rect.x - wl,
                rect.y - wt,
                rect.width + wl + wr,
                rect.height + wt + wb,
            );
            if let Some(cp) = &eff.clip_path {
                let cp_world = pt
                    .transforms
                    .world_with_offset(eff.transform_id, eff.local_offset)
                    .map_rect(cp.bounds);
                rect = clip_rect(rect, cp_world);
            }
            rect = clip_rect(rect, pt.clips.get(eff.clip_id).world_aabb);
        }
        match eff.parent {
            Some(p) => eid = p,
            None => break,
        }
    }
    rect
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
            || pn.needs_gpu_layer() != nn.needs_gpu_layer()
            || pn.clip_path != nn.clip_path
        {
            return false;
        }
        if pn.clip_path.is_some()
            || pn.needs_gpu_layer()
            || pn.has_active_filter()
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
fn caret_rects(items: &[DisplayItem], pt: &PropertyTrees, visible: bool) -> Vec<Rect> {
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
            let aa = world.world_aa_margin();
            let inflated = if aa > 0.0 {
                Rect::new(
                    mapped.x - aa,
                    mapped.y - aa,
                    mapped.width + 2.0 * aa,
                    mapped.height + 2.0 * aa,
                )
            } else {
                mapped
            };
            Some(clip_rect(inflated, pt.clips.get(item.clip_id).world_aabb))
        })
        .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
        .collect()
}

fn duplicate_keys(items: &[DisplayItem]) -> bool {
    let mut seen = HashSet::with_capacity(items.len());
    !items.iter().all(|item| seen.insert(item.key))
}

fn rect_is_finite(r: Rect) -> bool {
    r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite()
}

fn has_non_finite_geometry(items: &[DisplayItem], pt: &PropertyTrees) -> bool {
    items.iter().any(|item| {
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
    })
}

fn damaged_elements(scene: &Scene, damage: &Damage) -> u64 {
    if damage.is_empty() {
        return 0;
    }
    scene
        .elements()
        .iter()
        .filter(|element| damage.intersects(element.uia_bounds()))
        .count() as u64
}

fn clip_rect(rect: Rect, clip: Rect) -> Rect {
    let x = rect.x.max(clip.x);
    let y = rect.y.max(clip.y);
    let width = (rect.right().min(clip.right()) - x).max(0.0);
    let height = (rect.bottom().min(clip.bottom()) - y).max(0.0);
    Rect::new(x, y, width, height)
}
