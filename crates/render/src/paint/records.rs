//! 按窗口保留的绘制记录与 damage 产出（ADR-0042）。
//!
//! 场景构建发射每个可见元素的内容坐标绘制载荷；这里把它们与上次成功呈现
//! 的记录逐元素比较：
//!
//! - 记录内容相同的元素复用同一个 `Arc`，不重新构建；
//! - 内容变化、新出现或被滚动偏移移出/移入视口的元素重建记录；
//! - 画面变化的所有区域进入一个保守的 damage 集合，供宿主调度重绘。
//!
//! 记录使用未平移内容坐标，编码时才减去当前滚动偏移，因此纯滚动不重写任何
//! 记录，也不受“描边顺序按记录顺序”之外的影响。呈现始终是完整帧：damage
//! 只界定 CPU 记录重建与宿主重绘调度的范围，正确性不依赖上一帧的后备缓冲。
//!
//! 整客户区回退只在无法证明局部差异完整时发生：首帧、viewport/scale 变化、
//! 场景主题派生的调色板变化、布局全量重建（revision 断档或缺失 delta）、
//! revision 回退与内部不一致（重复元素身份、记录数与可见索引不一致）。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use zenui_presentation::NodeId;

use crate::gpu::RenderPalette;
use crate::layout::geometry::{Rect, Viewport};
use crate::scene::{Damage, PaintElement, Scene, translated};

use super::Scrollbar;

/// 一帧待编码的绘制记录；只有成功呈现后才成为已应用状态。
pub(crate) struct PaintFrame {
    pub(crate) elements: Vec<Arc<PaintElement>>,
    pub(crate) scrollbar: Option<Scrollbar>,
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
}

impl PaintStats {
    /// 本帧需要重绘的保守脏矩形集合；空表示画面没有变化。
    pub fn damage(&self) -> &Damage {
        &self.damage
    }

    /// 本帧重建的绘制记录数（元素记录含其装饰；滚动条覆盖层记一条）。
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
}

/// 上次成功呈现的绘制记录与呈现环境。
struct Applied {
    by_id: HashMap<NodeId, Arc<PaintElement>>,
    order: Vec<NodeId>,
    /// 记录所属的已应用滚动偏移。
    offset: i32,
    viewport: Viewport,
    palette: RenderPalette,
    caret_visible: bool,
    scrollbar: Option<Scrollbar>,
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
        let by_id = frame
            .elements
            .iter()
            .map(|element| (element.id, Arc::clone(element)))
            .collect();
        let order = frame.elements.iter().map(|element| element.id).collect();
        self.applied = Some(Applied {
            by_id,
            order,
            offset: frame.offset,
            viewport: frame.viewport,
            palette: frame.palette,
            caret_visible: frame.caret_visible,
            scrollbar: frame.scrollbar,
            revision: frame.revision,
        });
        self.prepared = None;
    }

    /// 丢弃已应用基线；下一次 `prepare` 从整个客户区回退。
    ///
    /// 设备创建/恢复与窗口重新显示使用：GPU 内容或窗口内容已经不可信，
    /// 必须从保留记录完整重建一帧。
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
        };
    }

    fn prepare_inner(&mut self, scene: &Scene, palette: RenderPalette) -> PaintStats {
        let viewport = scene.viewport();
        let offset = scene.scroll_offset();
        let scrollbar = scene.scrollbar();
        let caret_visible = scene.caret_visible();
        let elements = scene.paint_elements();
        let revision = scene.cache_key().snapshot_revision();
        let mut full = self.applied.is_none()
            || scene.layout_stats().full_rebuilds() > 0
            || elements.len() != scene.visible_count()
            || duplicate_ids(elements);
        if let Some(applied) = &self.applied {
            full |= applied.viewport != viewport
                || applied.palette != palette
                || revision < applied.revision;
        }
        let (damage, elements, rebuilt) = if full {
            let rebuilt = elements.len() as u64 + u64::from(scrollbar.is_some());
            (
                Damage::full(viewport),
                elements
                    .iter()
                    .map(|paint| Arc::new(paint.clone()))
                    .collect(),
                rebuilt,
            )
        } else {
            self.diff(viewport, offset, scrollbar, caret_visible, elements)
        };
        let damaged_elements = damaged_elements(scene, &damage);
        let damage_area = damage.area();
        let stats = PaintStats {
            damage,
            elements_rebuilt: rebuilt,
            damaged_elements,
            damage_area,
            full_rebuild: full,
        };
        self.frame = Some(PaintFrame {
            elements,
            scrollbar,
            offset,
            caret_visible,
            viewport,
            palette,
            revision,
        });
        stats
    }

    /// 逐元素比较已应用记录与本次发射，产出 damage 与待编码记录。
    fn diff(
        &self,
        viewport: Viewport,
        offset: i32,
        scrollbar: Option<Scrollbar>,
        caret_visible: bool,
        elements: &[PaintElement],
    ) -> (Damage, Vec<Arc<PaintElement>>, u64) {
        let applied = self
            .applied
            .as_ref()
            .expect("the caller checked the baseline");
        let mut damage = Damage::none();
        // 滚动整体平移画面：保守地把整个视口记为变化；记录本身仍按内容复用。
        let offset_changed = applied.offset != offset;
        if offset_changed {
            damage.absorb(&Damage::full(viewport), viewport);
        }
        let mut frame = Vec::with_capacity(elements.len());
        let mut rebuilt = 0_u64;
        let mut current: HashSet<NodeId> = HashSet::with_capacity(elements.len());
        for paint in elements {
            current.insert(paint.id);
            match applied.by_id.get(&paint.id) {
                Some(previous) if **previous == *paint => {
                    frame.push(Arc::clone(previous));
                }
                previous => {
                    if !offset_changed {
                        if let Some(previous) = previous {
                            damage.push_translated(&previous.bounds, applied.offset, viewport);
                        }
                        damage.push_translated(&paint.bounds, offset, viewport);
                    }
                    rebuilt += 1;
                    frame.push(Arc::new(paint.clone()));
                }
            }
        }
        if !offset_changed {
            // 消失的元素留下需要清除的旧像素。
            for id in &applied.order {
                if !current.contains(id)
                    && let Some(previous) = applied.by_id.get(id)
                {
                    damage.push_translated(&previous.bounds, applied.offset, viewport);
                }
            }
            // 绘制顺序变化可能改变重叠元素的覆盖关系；逐位比较键序列。
            for (index, previous) in applied.order.iter().enumerate() {
                if frame.get(index).map(|element| element.id) != Some(*previous) {
                    if let Some(previous) = applied.by_id.get(previous) {
                        damage.push_translated(&previous.bounds, applied.offset, viewport);
                    }
                    if let Some(next) = frame.get(index) {
                        damage.push_translated(&next.bounds, offset, viewport);
                    }
                }
            }
            // caret 可见性切换只影响 caret 几何；记录内容不因它重建。
            if applied.caret_visible != caret_visible {
                let mut caret_damage = Damage::none();
                for rect in caret_rects(
                    &applied.by_id,
                    &applied.order,
                    applied.offset,
                    applied.caret_visible,
                )
                .into_iter()
                .chain(caret_rects_from(&frame, offset, caret_visible))
                {
                    caret_damage.push(&rect, viewport);
                }
                damage.absorb(&caret_damage, viewport);
            }
        }
        // 滚动条覆盖层不是元素：轨道或 thumb 变化时并入旧/新几何。
        if applied.scrollbar != scrollbar {
            let mut overlay = Damage::none();
            if let Some(previous) = applied.scrollbar {
                overlay.push(&previous.track(), viewport);
                overlay.push(&previous.thumb(), viewport);
            }
            if let Some(next) = scrollbar {
                overlay.push(&next.track(), viewport);
                overlay.push(&next.thumb(), viewport);
            }
            damage.absorb(&overlay, viewport);
        }
        let rebuilt = rebuilt + u64::from(scrollbar.is_some() && applied.scrollbar != scrollbar);
        (damage, frame, rebuilt)
    }
}

impl Default for PaintCache {
    fn default() -> Self {
        Self::new()
    }
}

/// 已应用记录里 caret 可见时的 caret 矩形（场景坐标，仅视口内的）。
fn caret_rects(
    by_id: &HashMap<NodeId, Arc<PaintElement>>,
    order: &[NodeId],
    offset: i32,
    visible: bool,
) -> Vec<Rect> {
    if !visible {
        return Vec::new();
    }
    order
        .iter()
        .filter_map(|id| by_id.get(id))
        .filter_map(|element| element.caret)
        .map(|caret| translated(caret, offset))
        .collect()
}

/// 待编码记录里 caret 可见时的 caret 矩形（场景坐标）。
fn caret_rects_from(elements: &[Arc<PaintElement>], offset: i32, visible: bool) -> Vec<Rect> {
    if !visible {
        return Vec::new();
    }
    elements
        .iter()
        .filter_map(|element| element.caret)
        .map(|caret| translated(caret, offset))
        .collect()
}

fn duplicate_ids(elements: &[PaintElement]) -> bool {
    let mut seen = HashSet::with_capacity(elements.len());
    !elements.iter().all(|element| seen.insert(element.id))
}

fn damaged_elements(scene: &Scene, damage: &Damage) -> u64 {
    if damage.is_empty() {
        return 0;
    }
    scene
        .elements()
        .iter()
        .filter(|element| damage.intersects(element.rect()))
        .count() as u64
}
