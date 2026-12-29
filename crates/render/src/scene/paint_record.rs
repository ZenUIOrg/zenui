//! 场景绘制记录载荷、文本字形 run 与文本几何装饰类型。

use std::sync::{Arc, OnceLock};

pub(crate) fn empty_u32_arc() -> Arc<[u32]> {
    static EMPTY: OnceLock<Arc<[u32]>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([] as [u32; 0])))
}

fn root_span_map_arc() -> Arc<[u32]> {
    static ROOT_MAP: OnceLock<Arc<[u32]>> = OnceLock::new();
    Arc::clone(ROOT_MAP.get_or_init(|| Arc::from([0_u32])))
}

fn empty_i16_arc() -> Arc<[i16]> {
    static EMPTY: OnceLock<Arc<[i16]>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([] as [i16; 0])))
}

pub(crate) fn empty_scrollbars_arc() -> Arc<Vec<Scrollbar>> {
    static EMPTY: OnceLock<Arc<Vec<Scrollbar>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

pub(crate) fn empty_pseudo_elements_arc() -> Arc<Vec<super::PseudoSceneElement>> {
    static EMPTY: OnceLock<Arc<Vec<super::PseudoSceneElement>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

pub(crate) fn empty_row_bands_arc() -> Arc<Vec<super::SceneRowBand>> {
    static EMPTY: OnceLock<Arc<Vec<super::SceneRowBand>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

pub(crate) fn empty_decorations_arc() -> Arc<Vec<Decoration>> {
    static EMPTY: OnceLock<Arc<Vec<Decoration>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

pub(crate) fn empty_hidden_nodes_arc() -> Arc<std::collections::HashSet<NodeId>> {
    static EMPTY: OnceLock<Arc<std::collections::HashSet<NodeId>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(std::collections::HashSet::new())))
}

fn empty_chunks_arc() -> Arc<Vec<PaintChunk>> {
    static EMPTY: OnceLock<Arc<Vec<PaintChunk>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

fn empty_effect_spans_arc() -> Arc<Vec<EffectSpan>> {
    static EMPTY: OnceLock<Arc<Vec<EffectSpan>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

pub(crate) fn empty_text_runs_arc() -> Arc<[TextRun]> {
    static EMPTY: OnceLock<Arc<[TextRun]>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from([] as [TextRun; 0])))
}

pub(crate) fn text_runs_arc(runs: Vec<TextRun>) -> Arc<[TextRun]> {
    if runs.is_empty() {
        empty_text_runs_arc()
    } else {
        Arc::from(runs)
    }
}

pub(crate) fn empty_spatial_grid_arc() -> Arc<super::spatial_grid::SpatialGrid> {
    static EMPTY: OnceLock<Arc<super::spatial_grid::SpatialGrid>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(super::spatial_grid::SpatialGrid::default())))
}

pub(crate) fn empty_scroll_container_index_arc() -> Arc<std::collections::HashMap<NodeId, u32>> {
    static EMPTY: OnceLock<Arc<std::collections::HashMap<NodeId, u32>>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(std::collections::HashMap::new())))
}

pub(crate) fn empty_snap_targets_arc()
-> Arc<std::collections::HashMap<Option<NodeId>, Vec<super::scroll_snap::ScrollSnapTarget>>> {
    static EMPTY: OnceLock<
        Arc<std::collections::HashMap<Option<NodeId>, Vec<super::scroll_snap::ScrollSnapTarget>>>,
    > = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(std::collections::HashMap::new())))
}

use zenui_presentation::NodeId;
use zenui_style::cascade::FontSmoothingVal;

use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::{Point, Rect};
use crate::paint::Scrollbar;

#[allow(unused_imports)]
use super::element::SceneElement;
use super::paint_visuals::PaintVisuals;
use super::property_tree::{ClipId, EffectId, TransformId};
use super::pseudo::PaintKey;
use super::scroll::ScrollAxis;
use super::style::ResolvedStyle;
use super::text_decoration::PropagatedDecorationDraw;

/// 后端为该元素绘制哪一种内建视觉。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visual {
    /// `view` 与 `form` 容器。
    Container,
    /// `text` 元素；内容在 [`SceneElement::text`]。
    Text,
    /// `button`；`pressed` 来自类型化语义（旧名 `aria:pressed`）。
    Button {
        /// 该按钮当前是否处于按下/选中状态。
        pressed: bool,
    },
    /// `checkbox`；盒是绝对逻辑几何中的 16×16 方块。
    Checkbox {
        /// 已提交的勾选状态。
        checked: bool,
    },
    /// `text-input`；文本、caret 与 selection 反映本地编辑状态。
    TextInput,
    /// `icon`；字形、内容盒与镜像标记见 [`SceneElement::icon`]。
    Icon,
    /// `image`；内容盒、目标矩形与占位标记见 [`SceneElement::image`]。
    Image,
}

/// 一个已整形的绝对坐标 glyph run。
///
/// 相等性用于绘制记录复用：未变化的 run 必须逐位相同，因此字体句柄、
/// 字号、variation、baseline、彩色格式与每个字形位置都参与比较。彩色格式
/// 由字体表目录派生，同一个字体缓存内不会变化；它进入 run 身份是为了让
/// 绘制记录不会跨不同字体资产复用，并在调试与测试中显式报告绘制路径。
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    font: parley::FontData,
    font_size: f32,
    normalized_coords: Arc<[i16]>,
    baseline: f32,
    glyphs: Arc<[PositionedGlyph]>,
    skew_degrees: f32,
    embolden: bool,
    underline_thickness: f32,
    font_smoothing: FontSmoothingVal,
    color_format: crate::text::ColorGlyphFormat,
}

impl TextRun {
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        font: parley::FontData,
        font_size: f32,
        normalized_coords: Vec<i16>,
        baseline: f32,
        glyphs: Vec<PositionedGlyph>,
        skew_degrees: f32,
        underline_thickness: f32,
        font_smoothing: FontSmoothingVal,
    ) -> Self {
        Self::from_glyphs_arc(
            font,
            font_size,
            normalized_coords,
            baseline,
            Arc::from(glyphs),
            skew_degrees,
            false,
            underline_thickness,
            font_smoothing,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_glyphs_arc(
        font: parley::FontData,
        font_size: f32,
        normalized_coords: Vec<i16>,
        baseline: f32,
        glyphs: Arc<[PositionedGlyph]>,
        skew_degrees: f32,
        embolden: bool,
        underline_thickness: f32,
        font_smoothing: FontSmoothingVal,
    ) -> Self {
        let color_format = crate::text::classify_color_glyphs(&font);
        let skew_degrees = if !skew_degrees.is_finite() || skew_degrees.abs() < 1e-4 {
            0.0
        } else {
            skew_degrees.clamp(
                -crate::text::MAX_SYNTHETIC_OBLIQUE_DEG,
                crate::text::MAX_SYNTHETIC_OBLIQUE_DEG,
            )
        };
        let underline_thickness = if underline_thickness.is_finite() && underline_thickness > 0.0 {
            underline_thickness
        } else {
            0.0
        };
        Self {
            font,
            font_size,
            normalized_coords: if normalized_coords.is_empty() {
                empty_i16_arc()
            } else {
                Arc::from(normalized_coords)
            },
            baseline,
            glyphs,
            skew_degrees,
            embolden,
            underline_thickness,
            font_smoothing,
            color_format,
        }
    }

    /// 按固定偏移生成平移后的 run（共享 `normalized_coords` 与已缓存 `color_format`，单次分配字形切片）。
    pub(crate) fn translated_by(&self, translation: Point) -> Self {
        if translation.x == 0.0 && translation.y == 0.0 {
            return self.clone();
        }
        let glyphs: Arc<[PositionedGlyph]> = self
            .glyphs
            .iter()
            .map(|glyph| PositionedGlyph {
                id: glyph.id,
                x: glyph.x + translation.x,
                y: glyph.y + translation.y,
                advance: glyph.advance,
            })
            .collect();
        Self {
            font: self.font.clone(),
            font_size: self.font_size,
            normalized_coords: Arc::clone(&self.normalized_coords),
            baseline: self.baseline + translation.y,
            glyphs,
            skew_degrees: self.skew_degrees,
            embolden: self.embolden,
            underline_thickness: self.underline_thickness,
            font_smoothing: self.font_smoothing,
            color_format: self.color_format,
        }
    }

    /// 该 run 的 `-webkit-font-smoothing` 渲染提示。
    pub const fn font_smoothing(&self) -> FontSmoothingVal {
        self.font_smoothing
    }

    /// 字体合成加粗标记（由 Parley `synthesis().embolden()` 传入）。
    pub const fn embolden(&self) -> bool {
        self.embolden
    }

    /// 字体合成倾斜角度（度，`0.0` 表示无合成倾斜，由 Parley `synthesis().skew()` 传入）。
    pub const fn skew_degrees(&self) -> f32 {
        self.skew_degrees
    }

    /// 字体度量表声明的下划线粗细（逻辑像素；无效或缺失时为 `0.0`）。
    pub const fn underline_thickness(&self) -> f32 {
        self.underline_thickness
    }

    /// 该 run 使用的字体句柄。
    pub const fn font(&self) -> &parley::FontData {
        &self.font
    }

    /// 该 run 的字号（逻辑像素）。
    pub const fn font_size(&self) -> f32 {
        self.font_size
    }

    /// 可变字体的 normalized coords。
    pub fn normalized_coords(&self) -> &[i16] {
        &self.normalized_coords
    }

    /// run 的基线绝对 y 坐标。
    pub const fn baseline(&self) -> f32 {
        self.baseline
    }

    /// 绝对坐标下的已定位字形。
    pub fn glyphs(&self) -> &[PositionedGlyph] {
        &self.glyphs
    }

    /// 该 run 的字体声明的彩色字形格式。
    ///
    /// 分类只读字体表目录；它不改变 run 的字形、位置、caret、selection 或
    /// 辅助功能偏移，只决定绘制层尝试 COLR、位图还是轮廓。
    pub const fn color_glyph_format(&self) -> crate::text::ColorGlyphFormat {
        self.color_format
    }
}

/// 绝对逻辑坐标下的一个字形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// 字体内的 glyph ID。
    pub id: u32,
    /// 字形原点的绝对 x 坐标。
    pub x: f32,
    /// 字形原点的绝对 y 坐标。
    pub y: f32,
    /// 该字形的前进宽度。
    pub advance: f32,
}

/// 场景中的文本几何装饰：编辑状态与 `underline` / `line-through` 声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecorationKind {
    /// 输入获得焦点时的 caret。
    Caret,
    /// 非折叠 selection 的高亮。
    Selection,
    /// 组合中 preedit 的下划线。
    PreeditUnderline,
    /// Alt 助记符字符的下划线；只在 `SceneEnv` 声明助记符可见时出现。
    AccessKey,
    /// `underline` 声明的下划线。
    Underline,
    /// `overline` 声明的上划线。
    Overline,
    /// `line-through` 声明的删除线。
    Strikethrough,
}

/// caret、selection 或 preedit 下划线的一角。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decoration {
    pub(super) node: NodeId,
    pub(super) kind: DecorationKind,
    pub(super) rect: Rect,
}

impl Decoration {
    /// 装饰所属的文本输入。
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// 装饰类别。
    pub const fn kind(self) -> DecorationKind {
        self.kind
    }

    /// 装饰的绝对逻辑矩形。
    pub const fn rect(self) -> Rect {
        self.rect
    }
}

/// 文本选区在绘制层的呈现模式（场景与 UIA 仍始终保留完整逻辑选区几何）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionPaintMode {
    /// 控件未聚焦：不绘制选区高亮，消除失焦输入框残留高亮块。
    Hidden,
    /// 控件聚焦且宿主窗口激活：按 `::selection` 与主题完整绘制。
    Active,
    /// 控件聚焦但宿主窗口失活：以低对比度中性灰柔化显示。
    InactiveWindow,
}

/// 一个元素的本地坐标绘制记录载荷（边框盒左上角恒为 `(0, 0)`，ADR-0077 / ADR-0078）。
///
/// 所有内部几何（边框盒、墨迹包围盒、字形 run、装饰线、caret、图标与图像）均相对元素自身
/// 边框盒原点存储；位置偏移、祖先滚动与 CSS 2D 变换均保留在 [`super::TransformTree`] 与
/// [`DisplayItem::local_offset`] 中，因此滚动或祖先变换不重写记录内容。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintElement {
    /// 绘制记录的唯一增量身份（区分真实元素与其 `::before`/`::after` 合成盒）。
    pub(crate) paint_key: PaintKey,
    /// 归属的真实元素 `NodeId`（伪元素记录携带源元素 ID）。
    pub(crate) id: NodeId,
    /// 元素本地边框盒（恒为 `Rect::new(0.0, 0.0, width, height)`）。
    pub(crate) rect: Rect,
    /// 元素本地坐标系下的保守墨迹范围：边框盒并上阴影、外轮廓、字形与装饰的越界部分。
    pub(crate) bounds: Rect,
    pub(crate) visual: Visual,
    pub(crate) resolved: ResolvedStyle,
    /// 稀疏 S03/S04 扩展绘制属性（渐变、逐角圆角、逐边边框、内阴影、文本阴影/装饰、`clip-path` 等）。
    pub(crate) paint_visuals: Option<Arc<PaintVisuals>>,
    /// 布局求值后的内边距 `[top, right, bottom, left]`（供 `background-origin/clip: content-box`）。
    pub(crate) padding: [f32; 4],
    pub(crate) disabled: bool,
    pub(crate) hovered: bool,
    pub(crate) pointer_pressed: bool,
    /// 当前绘制的文本是否为 `<text-input>` 占位符（决定是否应用 `::placeholder` 文本覆写）。
    pub(crate) is_placeholder_text: bool,
    /// `<text-input>` 选区在绘制层的呈现模式（未聚焦隐藏、激活态完整绘制、后台窗口柔化）。
    pub(crate) selection_paint: SelectionPaintMode,
    /// selection 与 preedit 下划线，按绘制顺序；元素本地坐标。
    pub(crate) decorations: Vec<(DecorationKind, Rect)>,
    /// 由祖先元素沿流内后代传播并按本节点行几何物化的文本装饰；元素本地坐标。
    pub(crate) propagated_decorations: Vec<PropagatedDecorationDraw>,
    /// 该元素盒内的字形 run；元素本地坐标。
    pub(crate) text: Arc<[TextRun]>,
    /// 聚焦且可编辑、选区折叠、非组合态的视觉 caret；元素本地坐标。
    pub(crate) caret: Option<Rect>,
    /// 光标紧贴内容盒范围时的元素本地水平夹取区间 `(min_x, max_x)`，供物理像素吸附后仍严格留在内容盒内。
    pub(crate) caret_clamp_x: Option<(f32, f32)>,
    /// 图标字形与放置；元素本地坐标。
    pub(crate) icon: Option<IconElement>,
    /// 图像内容与放置；元素本地坐标。
    pub(crate) image: Option<ImageElement>,
    /// 元素前景内容（直接文本叶盒、输入内容盒、图标/图像内容盒）的本地命中区域。
    ///
    /// 当层叠上下文根拆分为桶 1 [`ElementPart::BackdropOnly`] 与桶 4 [`ElementPart::ForegroundOnly`] 时，
    /// 桶 4 仅在此区域内参与前景命中与滚动条遮挡，确保负 `z-index` 子项在根空白背景区仍可命中。
    pub(crate) foreground_hit_rects: Vec<Rect>,
    /// `frame="window"` 的 overlay 根：铺满客户区的定位层。
    pub(crate) window_frame_overlay: bool,
    /// 空 `<checkbox checked />` 使用原生 `accent-color` 勾选指示块（携带子节点时为 `false`）。
    pub(crate) checkbox_native_indicator: bool,
}

/// 元素在 CSS 2.2 Appendix E 层叠发射中的分段角色。
///
/// 不含前景内容或无后续交叠桶时以 [`Self::Full`] 单条发射（零拆分开销）；
/// 当层叠上下文根拥有前景内容（文本、装饰、caret、图标、图像、外轮廓）且存在负 `z-index` 或
/// 流内后代时，根拆分为桶 1 [`Self::BackdropOnly`]（外阴影、背景、内阴影、边框）与桶 4
/// [`Self::ForegroundOnly`]（文本、装饰、caret、图标、图像、外轮廓）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ElementPart {
    /// 完整绘制全部视觉层（正常路径）。
    Full,
    /// 仅绘制桶 1 背景/阴影/边框（负 `z-index` 子项之前）。
    BackdropOnly,
    /// 仅绘制桶 4 前景内容/文本/装饰/caret/外轮廓（负 `z-index` 子项之后）。
    ForegroundOnly,
}

/// 展示列表条目的唯一增量差分键（统一覆盖元素、伪元素、拆分前景与内联滚动条）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DisplayItemKey {
    /// 元素或 `::before`/`::after` 伪元素（含桶拆分角色）。
    Element(PaintKey, ElementPart),
    /// 容器或窗口根的内联覆盖式滚动条。
    Scrollbar(Option<NodeId>, ScrollAxis),
}

/// 展示列表条目载荷：共享局部绘制记录或内联滚动条。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DisplayPayload {
    /// 元素或伪元素的本地坐标绘制载荷。
    Element {
        element: Arc<PaintElement>,
        part: ElementPart,
    },
    /// 内联滚动条（位于所属容器非滚动边框坐标系；窗口根滚动条位于视口坐标系）。
    /// 装箱使 [`DisplayPayload`] 与元素变体保持紧凑（避免所有展示项因滚动条尺寸膨胀两倍）。
    Scrollbar(Box<Scrollbar>),
}

/// 按最终 CSS 2.2 Appendix E 绘制顺序排列的一条展示列表项。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DisplayItem {
    pub(crate) key: DisplayItemKey,
    pub(crate) owner_id: Option<NodeId>,
    /// 指向 `Scene::elements` 中活跃真实元素的 O(1) 下标；伪元素、滚动条与退出 overlay 条目为 `None`。
    pub(crate) scene_element_idx: Option<u32>,
    pub(crate) transform_id: TransformId,
    pub(crate) clip_id: ClipId,
    pub(crate) effect_id: EffectId,
    /// 在 `transform_id` 坐标系下的静态布局偏移（使上千同级元素共享同一 `TransformNode`）。
    pub(crate) local_offset: Point,
    /// 当前帧经过变换、裁剪与非轴对齐抗锯齿余量外扩后的世界空间绘制范围（供 damage 差分）。
    pub(crate) world_paint_bounds: Rect,
    /// 该条目是否会触发 `vello_gpu` 滤镜层（如模糊阴影/文本阴影），驱动 `EffectTree::finalize`。
    pub(crate) has_filter_op: bool,
    pub(crate) payload: DisplayPayload,
}

/// 共享同一个 [`EffectId`] 的连续展示列表条目块（供编码器与 S07 局部编码按块裁剪）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaintChunk {
    pub(crate) effect_id: EffectId,
    pub(crate) item_start: u32,
    pub(crate) item_end: u32,
    pub(crate) world_bounds: Rect,
}

/// 单个 [`EffectId`] 对应的连续非交错区间（由 CSS 层叠上下文保证严格树状嵌套）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EffectSpan {
    pub(crate) effect_id: EffectId,
    pub(crate) parent_span: Option<u32>,
    pub(crate) item_start: u32,
    pub(crate) item_end: u32,
    pub(crate) chunk_start: u32,
    pub(crate) chunk_end: u32,
    pub(crate) world_bounds: Rect,
}

/// 写时复制（COW）分页展示项表：每页固定 64 条，增量补丁更新 `K` 条最多复制 `K` 页，
/// 避免单节点悬停复制整张千/万节点 `Vec<DisplayItem>`。
#[derive(Clone, Debug, Default)]
pub(crate) struct PagedItems {
    pages: Vec<Arc<Vec<DisplayItem>>>,
    len: usize,
}

const ITEM_PAGE_SHIFT: usize = 6;
const ITEM_PAGE_SIZE: usize = 1 << ITEM_PAGE_SHIFT;
const ITEM_PAGE_MASK: usize = ITEM_PAGE_SIZE - 1;

impl PagedItems {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub(crate) fn get(&self, index: usize) -> Option<&DisplayItem> {
        if index >= self.len {
            return None;
        }
        self.pages[index >> ITEM_PAGE_SHIFT].get(index & ITEM_PAGE_MASK)
    }

    #[inline]
    pub(crate) fn push(&mut self, item: DisplayItem) {
        let page_idx = self.len >> ITEM_PAGE_SHIFT;
        if page_idx == self.pages.len() {
            let mut page = Vec::with_capacity(ITEM_PAGE_SIZE);
            page.push(item);
            self.pages.push(Arc::new(page));
        } else {
            Arc::make_mut(&mut self.pages[page_idx]).push(item);
        }
        self.len += 1;
    }

    #[inline]
    pub(crate) fn set(&mut self, index: usize, item: DisplayItem) {
        debug_assert!(index < self.len);
        let page = Arc::make_mut(&mut self.pages[index >> ITEM_PAGE_SHIFT]);
        page[index & ITEM_PAGE_MASK] = item;
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &DisplayItem> {
        self.pages.iter().flat_map(|page| page.iter())
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut DisplayItem> {
        self.pages
            .iter_mut()
            .flat_map(|page| Arc::make_mut(page).iter_mut())
    }

    pub(crate) fn iter_prefix(&self, count: usize) -> impl Iterator<Item = &DisplayItem> {
        let limit = count.min(self.len);
        let full_pages = limit >> ITEM_PAGE_SHIFT;
        let rem = limit & ITEM_PAGE_MASK;
        let total_pages = full_pages + usize::from(rem > 0);
        self.pages[..total_pages]
            .iter()
            .enumerate()
            .flat_map(move |(pi, page)| {
                let end = if pi < full_pages { page.len() } else { rem };
                page[..end].iter()
            })
    }
}

impl std::ops::Index<usize> for PagedItems {
    type Output = DisplayItem;

    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        &self.pages[index >> ITEM_PAGE_SHIFT][index & ITEM_PAGE_MASK]
    }
}

impl PartialEq for PagedItems {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len || self.pages.len() != other.pages.len() {
            return false;
        }
        self.pages
            .iter()
            .zip(other.pages.iter())
            .all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
    }
}

/// 一帧场景的完整 EffectSpan 分块展示列表（绘制、命中与 damage 共用同一份顺序）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DisplayList {
    pub(crate) items: PagedItems,
    pub(crate) chunks: Arc<Vec<PaintChunk>>,
    pub(crate) effect_spans: Arc<Vec<EffectSpan>>,
    /// 含图像载荷的展示项下标列表（0 图像页面直接 O(0) 跳过纹理同步）。
    pub(crate) image_item_indices: Arc<[u32]>,
    /// 需要统一 WGSL Render-Graph 离屏槽位的 `EffectSpan` 下标列表（活跃 `filter`/`mask` 或含 `backdrop-filter` 后代的非根 Backdrop Root）。
    pub(crate) filtered_span_indices: Arc<[u32]>,
    /// 携带活跃 CSS `backdrop-filter` 的 `EffectSpan` 下标列表（按绘制顺序排列，供传递性 damage 与波次合批使用）。
    pub(crate) backdrop_span_indices: Arc<[u32]>,
    /// `EffectId -> EffectSpan` 下标 O(1) 映射表（未映射槽位为 `u32::MAX`）。
    pub(crate) effect_to_span: Arc<[u32]>,
    /// 2D 均匀网格空间索引（按 `effective_paint_bounds` 建索引，供 O(K) damage 查询与局部编码召回）。
    pub(crate) spatial_grid: Arc<super::spatial_grid::SpatialGrid>,
    /// 缓存的索引结构合法性标志（在 `rebuild_derived_indices` 中一次计算，避免每帧 O(N) 重扫）。
    pub(crate) well_formed: bool,
}

impl Default for DisplayList {
    fn default() -> Self {
        Self {
            items: PagedItems::new(),
            chunks: empty_chunks_arc(),
            effect_spans: empty_effect_spans_arc(),
            image_item_indices: empty_u32_arc(),
            filtered_span_indices: empty_u32_arc(),
            backdrop_span_indices: empty_u32_arc(),
            effect_to_span: empty_u32_arc(),
            spatial_grid: empty_spatial_grid_arc(),
            well_formed: true,
        }
    }
}

impl DisplayList {
    /// 按 `EffectId` O(1) 查找所属的 `EffectSpan` 下标。
    #[inline]
    pub(crate) fn span_of_effect(&self, eid: EffectId) -> Option<u32> {
        let &idx = self.effect_to_span.get(eid.0 as usize)?;
        (idx != u32::MAX).then_some(idx)
    }

    /// 校验展示列表内部索引范围单调且无越界，防止损坏状态绕过完整帧回退（O(1) 读取缓存标志）。
    #[inline]
    pub(crate) const fn is_well_formed(&self) -> bool {
        self.well_formed
    }

    fn compute_well_formed(&self) -> bool {
        let n_items = self.items.len() as u32;
        let n_chunks = self.chunks.len() as u32;
        for chunk in self.chunks.iter() {
            if chunk.item_start > chunk.item_end || chunk.item_end > n_items {
                return false;
            }
        }
        for span in self.effect_spans.iter() {
            if span.item_start > span.item_end
                || span.item_end > n_items
                || span.chunk_start > span.chunk_end
                || span.chunk_end > n_chunks
            {
                return false;
            }
        }
        true
    }

    /// 一次性构建图像项索引、活跃滤镜 span 索引与 2D 空间网格（全量发射或退出嫁接完成后调用）。
    pub(crate) fn rebuild_derived_indices(
        &mut self,
        viewport: crate::layout::geometry::Viewport,
        pt: &super::property_tree::PropertyTrees,
    ) {
        let mut images = Vec::new();
        for (idx, item) in self.items.iter().enumerate() {
            if let DisplayPayload::Element { element, .. } = &item.payload
                && element.image.is_some()
            {
                images.push(idx as u32);
            }
        }
        self.image_item_indices = if images.is_empty() {
            empty_u32_arc()
        } else {
            Arc::from(images)
        };
        let mut filtered = Vec::new();
        let mut backdrops = Vec::new();
        if self.effect_spans.len() == 1 && self.effect_spans[0].effect_id == EffectId::ROOT {
            let eff = pt.effects.get(EffectId::ROOT);
            if eff.needs_offscreen_slot() && !eff.is_invisible() {
                filtered.push(0);
            }
            if eff.has_active_backdrop_filter()
                && !eff.is_invisible()
                && self.effect_spans[0].item_start < self.effect_spans[0].item_end
            {
                backdrops.push(0);
            }
            self.effect_to_span = root_span_map_arc();
        } else {
            let mut max_eid = 0_usize;
            for span in self.effect_spans.iter() {
                max_eid = max_eid.max(span.effect_id.0 as usize + 1);
            }
            let mut effect_to_span = vec![u32::MAX; max_eid];
            for (idx, span) in self.effect_spans.iter().enumerate() {
                effect_to_span[span.effect_id.0 as usize] = idx as u32;
                let eff = pt.effects.get(span.effect_id);
                if !pt.effects.is_effectively_invisible(span.effect_id) {
                    if eff.needs_offscreen_slot() {
                        filtered.push(idx as u32);
                    }
                    if eff.has_active_backdrop_filter() && span.item_start < span.item_end {
                        backdrops.push(idx as u32);
                    }
                }
            }
            self.effect_to_span = Arc::from(effect_to_span);
        }
        self.filtered_span_indices = if filtered.is_empty() {
            empty_u32_arc()
        } else {
            Arc::from(filtered)
        };
        self.backdrop_span_indices = if backdrops.is_empty() {
            empty_u32_arc()
        } else {
            Arc::from(backdrops)
        };
        self.spatial_grid = Arc::new(super::spatial_grid::SpatialGrid::build(
            viewport,
            &self.items,
            pt,
        ));
        self.well_formed = self.compute_well_formed();
    }
}
