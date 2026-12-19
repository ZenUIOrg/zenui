//! 按窗口保留的绘制记录与 damage 产出（ADR-0042）。
//!
//! 场景构建发射每个可见元素的内容坐标绘制载荷；这里把它们与上次成功呈现
//! 的记录逐元素比较：
//!
//! - 记录内容相同的元素复用同一个 `Arc`，不重新构建；
//! - 内容变化、新出现或被滚动偏移移出/移入视口的元素重建记录；
//! - 画面变化的所有区域进入一个保守的 damage 集合，供宿主调度重绘。
//!
//! 记录使用未平移内容坐标；每个条目另带这一帧的内容→场景平移与有效裁剪，
//! 编码时才应用。纯滚动不重写记录，只有平移或裁剪变化的条目进入 damage。
//! 呈现始终是完整帧：damage 只界定 CPU 记录重建与宿主重绘调度的范围，
//! 正确性不依赖上一帧的后备缓冲。
//!
//! 整客户区回退只在无法证明局部差异完整时发生：首帧、viewport/scale 变化、
//! 场景主题派生的调色板变化、布局全量重建（revision 断档或缺失 delta）、
//! revision 回退与内部不一致（重复元素身份、记录数与可见索引不一致）。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::gpu::RenderPalette;
use crate::layout::geometry::{Rect, Viewport};
use crate::scene::{Damage, PaintElement, PaintEntry, PaintKey, PaintMatrix, Scene};

use super::Scrollbar;

/// 一帧待编码的绘制条目。
pub(crate) struct PaintItem {
    pub(crate) element: Arc<PaintElement>,
    /// 内容坐标到场景坐标的仿射变换（滚动平移、元素的自身与祖先绘制变换）。
    pub(crate) transform: PaintMatrix,
    /// 该元素实际生效的裁剪（场景坐标）。
    pub(crate) clip: Rect,
}

impl PaintItem {
    fn from_entry(entry: &PaintEntry) -> Self {
        Self {
            element: Arc::new(entry.element.clone()),
            transform: entry.transform,
            clip: entry.clip,
        }
    }

    fn key(&self) -> PaintKey {
        self.element.paint_key
    }

    /// 条目的场景坐标绘制范围：内容 bounds 经绘制变换后的包围盒与裁剪相交。
    fn damage_rect(&self) -> Rect {
        clip_rect(self.transform.map_rect(self.element.bounds), self.clip)
    }
}

/// 一帧待编码的绘制记录；只有成功呈现后才成为已应用状态。
pub(crate) struct PaintFrame {
    pub(crate) items: Vec<PaintItem>,
    pub(crate) scrollbars: Vec<Scrollbar>,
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

    /// 本帧以替换标记绘制的字形数。
    ///
    /// 字形没有任何可绘制表示时（例如彩色字体只带不支持的原始位图数据、
    /// 且没有轮廓），绘制层在字形位置画一个确定性标记而不是失败或留白；
    /// 计数来自最近一次 [`crate::GpuRenderer::render_prepared`] 的编码。
    pub fn glyph_fallbacks(&self) -> u64 {
        self.glyph_fallbacks
    }

    pub(crate) fn set_glyph_fallbacks(&mut self, glyph_fallbacks: u64) {
        self.glyph_fallbacks = glyph_fallbacks;
    }
}

/// 上次成功呈现的绘制记录与呈现环境。
struct Applied {
    items: Vec<PaintItem>,
    by_key: HashMap<PaintKey, PaintItem>,
    order: Vec<PaintKey>,
    /// 记录所属的窗口根滚动偏移。
    offset: i32,
    viewport: Viewport,
    palette: RenderPalette,
    caret_visible: bool,
    scrollbars: Vec<Scrollbar>,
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
            .items
            .iter()
            .map(|item| (item.key(), clone_item(item)))
            .collect();
        let order = frame.items.iter().map(PaintItem::key).collect();
        self.applied = Some(Applied {
            items: frame.items,
            by_key,
            order,
            offset: frame.offset,
            viewport: frame.viewport,
            palette: frame.palette,
            caret_visible: frame.caret_visible,
            scrollbars: frame.scrollbars,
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
            glyph_fallbacks: 0,
        };
    }

    fn prepare_inner(&mut self, scene: &Scene, palette: RenderPalette) -> PaintStats {
        let viewport = scene.viewport();
        let offset = scene.scroll_offset();
        let scrollbars = scene.scrollbars().to_vec();
        let caret_visible = scene.caret_visible();
        let entries = scene.paint_elements();
        let revision = scene.cache_key().snapshot_revision();
        // 退出中的 overlay 只有绘制载荷，因此条目数可能多于可见元素数；
        // 少于可见数仍说明发射不完整。
        let mut full = self.applied.is_none()
            || scene.layout_stats().full_rebuilds() > 0
            || entries.len() < scene.visible_count()
            || duplicate_keys(entries);
        if let Some(applied) = &self.applied {
            full |= applied.viewport != viewport
                || applied.palette != palette
                || revision < applied.revision;
        }
        let (damage, items, rebuilt) = if full {
            let rebuilt = entries.len() as u64 + u64::from(!scrollbars.is_empty());
            (
                Damage::full(viewport),
                entries.iter().map(PaintItem::from_entry).collect(),
                rebuilt,
            )
        } else {
            self.diff(viewport, offset, &scrollbars, caret_visible, entries)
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
            items,
            scrollbars,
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
        scrollbars: &[Scrollbar],
        caret_visible: bool,
        entries: &[PaintEntry],
    ) -> (Damage, Vec<PaintItem>, u64) {
        let applied = self
            .applied
            .as_ref()
            .expect("the caller checked the baseline");
        let mut damage = Damage::none();
        // 整页滚动整体平移画面：保守地把整个视口记为变化；逐条目记录仍按
        // 内容复用，只有条目的平移/裁剪比较可以缩小容器内滚动的 damage。
        if applied.offset != offset {
            damage.absorb(&Damage::full(viewport), viewport);
        }
        let mut items = Vec::with_capacity(entries.len());
        let mut rebuilt = 0_u64;
        let mut current: HashSet<PaintKey> = HashSet::with_capacity(entries.len());
        for entry in entries {
            let key = entry.key();
            current.insert(key);
            let previous = applied.by_key.get(&key);
            let (element, content_changed) = match previous {
                Some(previous) if *previous.element == entry.element => {
                    (Arc::clone(&previous.element), false)
                }
                _ => {
                    rebuilt += 1;
                    (Arc::new(entry.element.clone()), true)
                }
            };
            let item = PaintItem {
                element,
                transform: entry.transform,
                clip: entry.clip,
            };
            let pose_changed = previous.is_none_or(|previous| {
                previous.transform != item.transform || previous.clip != item.clip
            });
            if content_changed || pose_changed {
                if let Some(previous) = previous {
                    damage.push(&previous.damage_rect(), viewport);
                }
                damage.push(&item.damage_rect(), viewport);
            }
            items.push(item);
        }
        // 消失的元素或伪元素留下需要清除的旧像素。
        for key in &applied.order {
            if !current.contains(key)
                && let Some(previous) = applied.by_key.get(key)
            {
                damage.push(&previous.damage_rect(), viewport);
            }
        }
        // 绘制顺序变化可能改变重叠元素的覆盖关系；逐位比较键序列。
        for (index, previous) in applied.order.iter().enumerate() {
            if items.get(index).map(PaintItem::key) != Some(*previous) {
                if let Some(previous) = applied.by_key.get(previous) {
                    damage.push(&previous.damage_rect(), viewport);
                }
                if let Some(next) = items.get(index) {
                    damage.push(&next.damage_rect(), viewport);
                }
            }
        }
        // caret 可见性切换只影响 caret 几何；记录内容不因它重建。
        if applied.caret_visible != caret_visible {
            let mut caret_damage = Damage::none();
            for rect in caret_rects(&applied.items, applied.caret_visible)
                .into_iter()
                .chain(caret_rects(&items, caret_visible))
            {
                caret_damage.push(&rect, viewport);
            }
            damage.absorb(&caret_damage, viewport);
        }
        // 滚动条覆盖层不是元素：轨道或 thumb 变化时并入旧/新几何。
        if applied.scrollbars != scrollbars {
            let mut overlay = Damage::none();
            for bar in &applied.scrollbars {
                overlay.push(&bar.track(), viewport);
                overlay.push(&bar.thumb(), viewport);
            }
            for bar in scrollbars {
                overlay.push(&bar.track(), viewport);
                overlay.push(&bar.thumb(), viewport);
            }
            damage.absorb(&overlay, viewport);
            rebuilt += u64::from(!scrollbars.is_empty() || !applied.scrollbars.is_empty());
        }
        (damage, items, rebuilt)
    }
}

impl Default for PaintCache {
    fn default() -> Self {
        Self::new()
    }
}

fn clone_item(item: &PaintItem) -> PaintItem {
    PaintItem {
        element: Arc::clone(&item.element),
        transform: item.transform,
        clip: item.clip,
    }
}

/// 已应用记录里 caret 可见时的 caret 矩形（场景坐标，已按条目裁剪）。
fn caret_rects(items: &[PaintItem], visible: bool) -> Vec<Rect> {
    if !visible {
        return Vec::new();
    }
    items
        .iter()
        .filter_map(|item| {
            let caret = item.element.caret?;
            Some(clip_rect(item.transform.map_rect(caret), item.clip))
        })
        .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
        .collect()
}

fn duplicate_keys(entries: &[PaintEntry]) -> bool {
    let mut seen = HashSet::with_capacity(entries.len());
    !entries.iter().all(|entry| seen.insert(entry.key()))
}

fn damaged_elements(scene: &Scene, damage: &Damage) -> u64 {
    if damage.is_empty() {
        return 0;
    }
    scene
        .elements()
        .iter()
        .filter(|element| damage.intersects(element.clipped_rect()))
        .count() as u64
}

fn clip_rect(rect: Rect, clip: Rect) -> Rect {
    let x = rect.x.max(clip.x);
    let y = rect.y.max(clip.y);
    let width = (rect.right().min(clip.right()) - x).max(0.0);
    let height = (rect.bottom().min(clip.bottom()) - y).max(0.0);
    Rect::new(x, y, width, height)
}
