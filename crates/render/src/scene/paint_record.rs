//! 场景绘制记录载荷、文本字形 run 与文本几何装饰类型。

use std::sync::Arc;

use zenui_presentation::NodeId;

use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::Rect;

#[allow(unused_imports)]
use super::element::SceneElement;
use super::motion::PaintMatrix;
use super::paint_visuals::PaintVisuals;
use super::pseudo::PaintKey;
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
    normalized_coords: Vec<i16>,
    baseline: f32,
    glyphs: Vec<PositionedGlyph>,
    skew_degrees: f32,
    underline_thickness: f32,
    color_format: crate::text::ColorGlyphFormat,
}

impl TextRun {
    pub(crate) fn new(
        font: parley::FontData,
        font_size: f32,
        normalized_coords: Vec<i16>,
        baseline: f32,
        glyphs: Vec<PositionedGlyph>,
        skew_degrees: f32,
        underline_thickness: f32,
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
            normalized_coords,
            baseline,
            glyphs,
            skew_degrees,
            underline_thickness,
            color_format,
        }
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

/// 一个可见元素的绘制记录载荷；坐标全部是未平移的内容坐标（ADR-0010）。
///
/// 场景发射时与 [`SceneElement`] 在同一遍遍历中产出：`SceneElement` 保留
/// 已平移的公开几何，这里保留绘制与绘制记录比较所需的输入。滚动只改变
/// 绘制时应用的偏移，不改变这些值，因此滚动不会重写绘制记录。
///
/// 相等性定义“绘制输出相同”：字段覆盖背景、边框、装饰、文本与 caret 的
/// 全部输入。位置移动、颜色角色或字形变化都会使记录重建；记录本身不解析
/// 调色板，颜色角色在编码时按当前调色板解析。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintElement {
    /// 绘制记录的唯一增量身份（区分真实元素与其 `::before`/`::after` 合成盒）。
    pub(crate) paint_key: PaintKey,
    /// 归属的真实元素 `NodeId`（伪元素记录携带源元素 ID）。
    pub(crate) id: NodeId,
    /// 元素边框盒；内容坐标。
    pub(crate) rect: Rect,
    /// 该记录可能覆盖的范围：边框盒并上字形与装饰的越界部分；内容坐标。
    pub(crate) bounds: Rect,
    pub(crate) visual: Visual,
    pub(crate) resolved: ResolvedStyle,
    /// 稀疏 S03 扩展绘制属性（渐变、逐角圆角、逐边边框、内阴影、文本阴影/装饰等）。
    pub(crate) paint_visuals: Option<Arc<PaintVisuals>>,
    /// 布局求值后的内边距 `[top, right, bottom, left]`（供 `background-origin/clip: content-box`）。
    pub(crate) padding: [f32; 4],
    pub(crate) disabled: bool,
    pub(crate) hovered: bool,
    pub(crate) pointer_pressed: bool,
    /// 当前绘制的文本是否为 `<text-input>` 占位符（决定是否应用 `::placeholder` 文本覆写）。
    pub(crate) is_placeholder_text: bool,
    /// selection 与 preedit 下划线，按绘制顺序；内容坐标。
    pub(crate) decorations: Vec<(DecorationKind, Rect)>,
    /// 由祖先元素沿流内后代传播并按本节点行几何物化的文本装饰（保留声明祖先颜色与样式）。
    pub(crate) propagated_decorations: Vec<PropagatedDecorationDraw>,
    /// 该元素盒内的字形 run；内容坐标。
    pub(crate) text: Vec<TextRun>,
    /// 聚焦输入的 caret；是否绘制由场景级可见性在编码时决定，内容坐标。
    pub(crate) caret: Option<Rect>,
    /// 图标字形与放置；内容坐标，滚动只改变编码时的平移。
    pub(crate) icon: Option<IconElement>,
    /// 图像内容与放置；内容坐标，滚动只改变编码时的平移。
    pub(crate) image: Option<ImageElement>,
    /// `frame="window"` 的 overlay 根：铺满客户区的定位层。
    ///
    /// 定位层不铺 intrinsic 容器表面色，否则会盖住整个页面；模态面板因此
    /// 只剩背板压暗，非模态 drawer 直接挡住页面。
    pub(crate) window_frame_overlay: bool,
}

/// 一个可见元素的绘制载荷：未平移内容坐标的记录、这一帧的内容→场景平移
/// 与有效裁剪。
///
/// 平移与裁剪随滚动变化，但不进入绘制记录的内容相等性；记录本身仍按内容
/// 复用，滚动只改变编码时应用的偏移。
#[derive(Clone, Debug)]
pub(crate) struct PaintEntry {
    pub(crate) element: PaintElement,
    /// 内容坐标到场景坐标的仿射变换；包含滚动平移、元素自身与祖先的绘制
    /// 变换以及 overlay 进出场。
    pub(crate) transform: PaintMatrix,
    pub(crate) clip: Rect,
}

impl PaintEntry {
    pub(crate) const fn key(&self) -> PaintKey {
        self.element.paint_key
    }

    pub(crate) const fn owner_id(&self) -> NodeId {
        self.element.paint_key.owner_id()
    }
}
