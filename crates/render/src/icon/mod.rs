//! 矢量图标统一管线：编译期零未用链接开销 [`IconGlyph`]、运行时自定义 [`IconShape`]、
//! 版本化 [`IconRegistry`] 与已放置的 [`IconElement`] 几何。
//!
//! - 推荐主路径为 `<icon glyph={zenui::icons::CHECK} />` 或 `icon_svg!`/`icon_file!`，
//!   坐标在编译期归一化为 `max(viewbox_w, viewbox_h) == 24.0` 的 Q8.8 定点字节码；
//! - 方向性图标由 [`IconFlags::RTL_MIRROR`] 标记，在 `:dir(rtl)` 下经单源
//!   `should_auto_mirror_icon` 自动水平镜像（`<icon mirror={false} />` 可显式关闭）；
//! - 运行时仍可通过 [`IconRegistry`] 为具名图标注册主题级覆盖，或用 [`IconShape`]
//!   动态构造 SVG `d` / 程序化图标（统一编码为同一份 Q8.8 [`ResolvedIconGlyph`] 走三泳道管线）。

pub(crate) mod compositor_raster;
pub(crate) mod decode;
mod svg;

pub use compositor_raster::rasterize_compositor_icon_bgra;
pub use svg::SvgPathError;
pub use zenui_asset::{
    ICON_DESIGN_SIZE, IconBytecodeError, IconCap, IconFlags, IconGlyph, IconGlyphData, IconJoin,
    IconLayerPaint, IconRegistry, OwnedIconGlyph, ResolvedIconGlyph,
};

use std::fmt;
use std::sync::Arc;

use crate::layout::geometry::{Point, Rect};

/// 设计坐标中的一个点；坐标以 1/64 设计单位定点存储（供遗留 [`IconShape`] 构造器使用）。
///
/// 非有限输入按 0 处理，与 [`Length`](zenui_style::Length) 的定点规则一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IconPoint {
    x: i32,
    y: i32,
}

impl IconPoint {
    /// 由设计坐标构造；坐标乘以 64 后四舍五入。
    pub fn new(x: f32, y: f32) -> Self {
        Self::from_fixed(fixed(x), fixed(y))
    }

    /// 由 1/64 设计单位定点值构造。
    pub const fn from_fixed(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// x 的设计坐标。
    pub fn x(self) -> f32 {
        self.x as f32 / 64.0
    }

    /// y 的设计坐标。
    pub fn y(self) -> f32 {
        self.y as f32 / 64.0
    }

    pub(super) const fn fixed_x(self) -> i32 {
        self.x
    }

    pub(super) const fn fixed_y(self) -> i32 {
        self.y
    }
}

fn fixed(value: f32) -> i32 {
    if value.is_finite() {
        (value * 64.0).round() as i32
    } else {
        0
    }
}

/// 图标路径的一条命令；坐标是 24×24 设计坐标中的点。
///
/// 路径必须以 [`IconCommand::MoveTo`] 开头；第一个 `MoveTo` 之前的其它命令
/// 在绘制时被忽略，因此手工构造的路径不会触发渲染器断言。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconCommand {
    /// 开始一个新的子路径。
    MoveTo(IconPoint),
    /// 直线到目标点。
    LineTo(IconPoint),
    /// 二次贝塞尔曲线。
    QuadTo {
        /// 控制点。
        control: IconPoint,
        /// 终点。
        to: IconPoint,
    },
    /// 三次贝塞尔曲线。
    CubicTo {
        /// 第一个控制点。
        control1: IconPoint,
        /// 第二个控制点。
        control2: IconPoint,
        /// 终点。
        to: IconPoint,
    },
    /// 闭合当前子路径。
    Close,
}

impl IconCommand {
    /// [`IconCommand::MoveTo`]。
    pub fn move_to(x: f32, y: f32) -> Self {
        Self::MoveTo(IconPoint::new(x, y))
    }

    /// [`IconCommand::LineTo`]。
    pub fn line_to(x: f32, y: f32) -> Self {
        Self::LineTo(IconPoint::new(x, y))
    }

    /// [`IconCommand::QuadTo`]。
    pub fn quad_to(control_x: f32, control_y: f32, x: f32, y: f32) -> Self {
        Self::QuadTo {
            control: IconPoint::new(control_x, control_y),
            to: IconPoint::new(x, y),
        }
    }

    /// [`IconCommand::CubicTo`]。
    pub fn cubic_to(
        control1_x: f32,
        control1_y: f32,
        control2_x: f32,
        control2_y: f32,
        x: f32,
        y: f32,
    ) -> Self {
        Self::CubicTo {
            control1: IconPoint::new(control1_x, control1_y),
            control2: IconPoint::new(control2_x, control2_y),
            to: IconPoint::new(x, y),
        }
    }
}

#[derive(Debug)]
struct IconPathInner {
    commands: Arc<[IconCommand]>,
    fill: bool,
}

/// 一条图标子路径：描边轮廓或填充区域。
#[derive(Clone)]
pub struct IconPath {
    inner: Arc<IconPathInner>,
}

impl PartialEq for IconPath {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
            || (self.inner.fill == other.inner.fill && self.inner.commands == other.inner.commands)
    }
}

impl Eq for IconPath {}

impl fmt::Debug for IconPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IconPath")
            .field("commands", &self.inner.commands)
            .field("fill", &self.inner.fill)
            .finish()
    }
}

impl IconPath {
    /// 一条描边路径。
    pub fn stroked(commands: impl IntoIterator<Item = IconCommand>) -> Self {
        Self::new(commands, false)
    }

    /// 一条填充路径。
    pub fn filled(commands: impl IntoIterator<Item = IconCommand>) -> Self {
        Self::new(commands, true)
    }

    /// 从 SVG 2 路径数据字符串（`d="..."`）构造一条描边路径。
    ///
    /// # Errors
    ///
    /// 输入语法无效、坐标越界或超出单条路径上限时返回 [`SvgPathError`]。
    pub fn from_svg_d(d: &str) -> Result<Self, SvgPathError> {
        svg::parse_icon_path(d, false)
    }

    /// 从 SVG 2 路径数据字符串（`d="..."`）构造一条填充路径。
    ///
    /// # Errors
    ///
    /// 输入语法无效、坐标越界或超出单条路径上限时返回 [`SvgPathError`]。
    pub fn filled_from_svg_d(d: &str) -> Result<Self, SvgPathError> {
        svg::parse_icon_path(d, true)
    }

    fn new(commands: impl IntoIterator<Item = IconCommand>, fill: bool) -> Self {
        Self {
            inner: Arc::new(IconPathInner {
                commands: commands.into_iter().collect::<Vec<_>>().into(),
                fill,
            }),
        }
    }

    /// 路径命令，按声明顺序。
    pub fn commands(&self) -> &[IconCommand] {
        &self.inner.commands
    }

    /// 是填充路径还是描边路径。
    pub fn is_filled(&self) -> bool {
        self.inner.fill
    }
}

/// 程序化或 SVG 2 `d` 字符串构造的运行时自定义图标字形。
///
/// 通过 `From<IconShape> for ResolvedIconGlyph` 统一编码为 Q8.8 字节码，可直接注册至
/// [`IconRegistry`] 并享受完整的三泳道 GPU/DComp 加速管线。空字形合法但不绘制。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IconShape {
    paths: Arc<[IconPath]>,
}

impl IconShape {
    /// 由子路径构造。
    ///
    /// ```
    /// use zenui_render::{IconCommand, IconPath, IconShape};
    ///
    /// let check = IconShape::new([IconPath::stroked([
    ///     IconCommand::move_to(4.0, 12.0),
    ///     IconCommand::line_to(9.0, 17.0),
    ///     IconCommand::line_to(20.0, 7.0),
    /// ])]);
    /// assert_eq!(check.paths().len(), 1);
    /// ```
    pub fn new(paths: impl IntoIterator<Item = IconPath>) -> Self {
        Self {
            paths: paths.into_iter().collect::<Vec<_>>().into(),
        }
    }

    /// 子路径，按声明顺序。
    pub fn paths(&self) -> &[IconPath] {
        &self.paths
    }

    /// 是否没有任何子路径。
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// 从单条 SVG 2 路径数据字符串（`d="..."`）构造描边图标字形。
    ///
    /// # Errors
    ///
    /// 路径数据语法无效、坐标越界或超出上限时返回 [`SvgPathError`]。
    pub fn from_svg_path(d: &str) -> Result<Self, SvgPathError> {
        Ok(Self::new([IconPath::from_svg_d(d)?]))
    }

    /// 从一组 SVG 2 路径数据字符串构造描边图标字形（适用于 Lucide 等 24×24 描边图标）。
    ///
    /// # Errors
    ///
    /// 任一条路径数据语法无效、坐标越界或超出上限时返回 [`SvgPathError`]。
    pub fn from_svg_paths<I, S>(paths: I) -> Result<Self, SvgPathError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        svg::parse_icon_shape(paths)
    }
}

/// 场景解析后的单个图标条目（已解析字形 + `<icon mirror={false} />` 关闭位）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedIconEntry {
    pub(crate) glyph: ResolvedIconGlyph,
    pub(crate) mirror_opt_out: bool,
}

/// 一个已放置的图标：统一 Q8.8 字形、目标内容盒、描边宽度与自动镜像上下文。
///
/// 场景按内容盒与字形归一化 `viewBox` 等比缩放并居中；[`Self::point`] 给出设计坐标在场景逻辑
/// 坐标中的位置，[`Self::stroke_width`] 给出缩放后的描边宽度。
#[derive(Clone, Debug, PartialEq)]
pub struct IconElement {
    glyph: ResolvedIconGlyph,
    rect: Rect,
    stroke: f32,
    stroke_width_explicit: bool,
    mirror_opt_out: bool,
    own_transform_identity: bool,
    transform_origin_default_center: bool,
    animated_scale: bool,
}

impl IconElement {
    /// 构造默认变换上下文的已放置图标（供场景构建与单测使用）。
    pub(crate) fn new(
        glyph: impl Into<ResolvedIconGlyph>,
        rect: Rect,
        stroke: f32,
        stroke_width_explicit: bool,
        mirror_opt_out: bool,
    ) -> Self {
        let glyph = glyph.into();
        let effective_stroke = if stroke_width_explicit {
            stroke
        } else if glyph.default_stroke() > 0.0 {
            glyph.default_stroke()
        } else {
            stroke
        };
        Self {
            glyph,
            rect,
            stroke: effective_stroke,
            stroke_width_explicit,
            mirror_opt_out,
            own_transform_identity: true,
            transform_origin_default_center: true,
            animated_scale: false,
        }
    }

    /// 注入本元素的局部变换与动效缩放上下文，供单源 `should_auto_mirror_icon` 与半倍频程分桶使用。
    #[must_use]
    pub(crate) const fn with_transform_context(
        mut self,
        own_transform_identity: bool,
        transform_origin_default_center: bool,
        animated_scale: bool,
    ) -> Self {
        self.own_transform_identity = own_transform_identity;
        self.transform_origin_default_center = transform_origin_default_center;
        self.animated_scale = animated_scale;
        self
    }

    /// 构造剥离世界坐标与帧瞬态变换上下文的 0° 规范化副本，供合成器离载精灵键复用与原位平移/枢轴更新。
    #[must_use]
    pub(crate) fn for_compositor_sprite(&self) -> Self {
        let mut copy = self.clone();
        copy.rect = Rect::new(0.0, 0.0, self.rect.width, self.rect.height);
        copy.mirror_opt_out = false;
        copy.own_transform_identity = true;
        copy.transform_origin_default_center = true;
        copy.animated_scale = false;
        copy
    }

    /// 已解析的统一 Q8.8 图标字形。
    pub const fn glyph(&self) -> &ResolvedIconGlyph {
        &self.glyph
    }

    /// 图标静态能力与边界标记。
    pub fn flags(&self) -> IconFlags {
        self.glyph.flags()
    }

    /// 是否显式声明了 `<icon mirror={false} />`。
    pub const fn mirror_opt_out(&self) -> bool {
        self.mirror_opt_out
    }

    /// CSS 是否显式覆写了 `stroke-width`。
    pub(crate) const fn stroke_width_explicit(&self) -> bool {
        self.stroke_width_explicit
    }

    /// 自身局部变换是否为单位矩阵。
    pub(crate) const fn own_transform_identity(&self) -> bool {
        self.own_transform_identity
    }

    /// `transform-origin` 是否为默认中心。
    pub(crate) const fn transform_origin_default_center(&self) -> bool {
        self.transform_origin_default_center
    }

    /// 是否存在活动变换/缩放动画（启用半倍频程分桶平滑缩放）。
    #[cfg(any(feature = "gpu", test))]
    pub(crate) const fn is_animated_scale(&self) -> bool {
        self.animated_scale
    }

    /// 图标内容盒：元素边框盒去掉边框与内边距，场景坐标。
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// 声明或默认的描边宽度，单位是归一化设计坐标（主边长 24）。
    pub const fn stroke(&self) -> f32 {
        self.stroke
    }

    /// 归一化 `viewBox` 尺寸 `(w, h)`（满足 `max(w, h) == 24.0`，零值按 `24.0` 保护）。
    pub fn viewbox_size(&self) -> (f32, f32) {
        let w = self.glyph.viewbox_width();
        let h = self.glyph.viewbox_height();
        (
            if w > 0.0 { w } else { ICON_DESIGN_SIZE },
            if h > 0.0 { h } else { ICON_DESIGN_SIZE },
        )
    }

    /// 设计坐标到逻辑像素的等比缩放系数。
    pub fn scale(&self) -> f32 {
        let (vw, vh) = self.viewbox_size();
        (self.rect.width / vw).min(self.rect.height / vh)
    }

    /// 归一化 `viewBox` 左上角在当前坐标系中的逻辑起点（等比居中）。
    pub fn origin(&self) -> Point {
        let (vw, vh) = self.viewbox_size();
        let scale = self.scale();
        Point::new(
            self.rect.x + (self.rect.width - vw * scale) * 0.5,
            self.rect.y + (self.rect.height - vh * scale) * 0.5,
        )
    }

    /// 缩放后的描边宽度（逻辑像素）。
    pub fn stroke_width(&self) -> f32 {
        self.stroke * self.scale()
    }

    /// 计入尖角/方帽外扩倍数后的最大半描边留白（逻辑像素）。
    pub fn stroke_pad_logical(&self) -> f32 {
        self.stroke_width() * 0.5 * self.glyph.stroke_pad_factor()
    }

    /// 一个设计坐标点在场景逻辑坐标中的位置（等比缩放并居中）。
    pub fn point(&self, point: IconPoint) -> Point {
        let scale = self.scale();
        let origin = self.origin();
        Point::new(origin.x + point.x() * scale, origin.y + point.y() * scale)
    }

    /// 按条目平移量把内容坐标图标放到场景坐标；x/y 同时生效。
    pub(crate) fn translated(mut self, translation: Point) -> Self {
        self.rect = Rect::new(
            self.rect.x + translation.x,
            self.rect.y + translation.y,
            self.rect.width,
            self.rect.height,
        );
        self
    }
}

#[cfg(test)]
mod tests;
