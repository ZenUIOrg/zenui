//! 内建与自定义矢量图标：设计坐标、路径数据、注册表与已放置的图标几何。
//!
//! 图标路径在 24×24 的设计坐标中声明，坐标以 1/64 单位定点存储，因此路径
//! 数据可比较、可跨场景缓存复用，也不引入浮点误差。场景把图标按元素内容盒
//! 等比缩放并居中；描边宽度同样按设计坐标解释，绘制裁剪到内容盒加半个描边
//! 宽度。方向性图标通过 Tailwind 4.3.5 的 `rtl:-scale-x-100` 水平翻转。
//!
//! 内建集合 `BuiltinIcon`（受 `builtin-icons` 特性门控）由 `data/lucide.tsv`（钉住官方 `lucide@0.474.0`）单源生成；
//! 应用可以在 [`IconRegistry`] 中用稳定名称登记自定义路径（含 SVG 2 `d` 字符串）。
//! 注册项优先于内建名称，因此同一个名称可以整体替换内建字形。场景在构建期解析名称，
//! 未知名称是显式错误，不回退到占位图形。

#[cfg(feature = "builtin-icons")]
mod builtin;
pub(crate) mod compositor_raster;
mod svg;

#[cfg(feature = "builtin-icons")]
pub use builtin::BuiltinIcon;
pub use compositor_raster::rasterize_compositor_icon_bgra;
pub use svg::SvgPathError;

use std::fmt;
use std::sync::{Arc, OnceLock};

use vello_common::kurbo::{BezPath, Point as KurboPoint};

use crate::layout::geometry::{Point, Rect};

/// 图标设计坐标系的边长：路径坐标按这个正方形等比映射到元素内容盒。
pub const ICON_DESIGN_SIZE: f32 = 24.0;

/// 设计坐标中的一个点；坐标以 1/64 设计单位定点存储。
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

/// 图标路径的一条命令；坐标是设计坐标中的点。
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
    design_path: OnceLock<BezPath>,
    #[cfg(feature = "gpu")]
    fingerprint: OnceLock<u64>,
}

/// 一条图标子路径：描边轮廓或填充区域。
///
/// 内建 Lucide 图标统一使用描边路径；自定义图标可按需选择描边或填充。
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
    /// 坐标按 24×24 设计坐标解释，椭圆弧（`A`/`a`）自动展开为三次贝塞尔段；
    /// 描边微点段（如 `M12 16h.01`）在 1/64 定点量化后仍保留最小非零长度，
    /// 确保圆端描边稳定绘制圆点。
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
                design_path: OnceLock::new(),
                #[cfg(feature = "gpu")]
                fingerprint: OnceLock::new(),
            }),
        }
    }

    /// 惰性缓存的路径结构指纹，供 GPU 图标图集 O(1) 索引。
    #[cfg(feature = "gpu")]
    pub(crate) fn fingerprint(&self) -> u64 {
        *self.inner.fingerprint.get_or_init(|| {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            self.inner.fill.hash(&mut hasher);
            self.inner.commands.len().hash(&mut hasher);
            for cmd in self.inner.commands.iter() {
                cmd.hash(&mut hasher);
            }
            hasher.finish()
        })
    }

    /// 路径命令，按声明顺序。
    pub fn commands(&self) -> &[IconCommand] {
        &self.inner.commands
    }

    /// 是填充路径还是描边路径。
    pub fn is_filled(&self) -> bool {
        self.inner.fill
    }

    /// 惰性缓存的 24×24 设计坐标 `BezPath`，供每帧绘制零分配复用。
    pub(crate) fn design_bez_path(&self) -> &BezPath {
        self.inner.design_path.get_or_init(|| {
            let mut bezier = BezPath::new();
            let mut started = false;
            for command in self.inner.commands.iter() {
                match *command {
                    IconCommand::MoveTo(point) => {
                        bezier.move_to(KurboPoint::new(f64::from(point.x()), f64::from(point.y())));
                        started = true;
                    }
                    IconCommand::LineTo(point) if started => {
                        bezier.line_to(KurboPoint::new(f64::from(point.x()), f64::from(point.y())));
                    }
                    IconCommand::QuadTo { control, to } if started => {
                        bezier.quad_to(
                            KurboPoint::new(f64::from(control.x()), f64::from(control.y())),
                            KurboPoint::new(f64::from(to.x()), f64::from(to.y())),
                        );
                    }
                    IconCommand::CubicTo {
                        control1,
                        control2,
                        to,
                    } if started => {
                        bezier.curve_to(
                            KurboPoint::new(f64::from(control1.x()), f64::from(control1.y())),
                            KurboPoint::new(f64::from(control2.x()), f64::from(control2.y())),
                            KurboPoint::new(f64::from(to.x()), f64::from(to.y())),
                        );
                    }
                    IconCommand::Close if started => bezier.close_path(),
                    _ => {}
                }
            }
            bezier
        })
    }
}

/// 一个图标字形：一条或多条子路径。
///
/// 空字形合法但不绘制；场景不会为空字形回退到占位图形。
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

    /// 图标形状的确定性内容指纹（配合结构相等校验供 GPU 图集无 ABA 命中）。
    #[cfg(feature = "gpu")]
    pub(crate) fn content_hash(&self) -> u64 {
        let mut acc = 0xcbf2_9ce4_8422_2325_u64 ^ (self.paths.len() as u64);
        for path in self.paths.iter() {
            acc = acc.wrapping_mul(0x0100_0000_01b3) ^ path.fingerprint();
        }
        acc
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
    /// 空迭代器构造合法的空字形；任一路径无效时返回 [`SvgPathError`]。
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

/// 自定义图标登记表；名称是稳定身份。
///
/// 登记项优先于内建 `BuiltinIcon`（受 `builtin-icons` 特性门控）：用同一个名称登记自定义字形会整体替换内建
/// 字形。同一名称重复登记时后一次替换前一次，顺序不变。空名称不会被任何
/// `icon` 元素选中，因为 `name` 属性必须是非空文本。
///
/// ```
/// use zenui_render::{IconCommand, IconPath, IconRegistry, IconShape};
///
/// let mark = IconShape::new([IconPath::filled([
///     IconCommand::move_to(4.0, 4.0),
///     IconCommand::line_to(20.0, 4.0),
///     IconCommand::line_to(12.0, 20.0),
///     IconCommand::Close,
/// ])]);
/// let registry = IconRegistry::new().with("app-mark", mark.clone());
/// assert_eq!(registry.resolve("app-mark"), Some(mark));
/// assert!(registry.resolve("check").is_some(), "built-ins stay resolvable");
/// assert!(registry.resolve("app-missing").is_none());
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IconRegistry {
    entries: Vec<(String, IconShape)>,
}

impl IconRegistry {
    /// 空登记表；内建图标不在这里，仍然可以解析。
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// 登记一个图标并返回登记表，便于链式构造。
    pub fn with(mut self, name: impl Into<String>, shape: IconShape) -> Self {
        self.register(name, shape);
        self
    }

    /// 登记或替换一个图标；同名条目原位更新。
    pub fn register(&mut self, name: impl Into<String>, shape: IconShape) {
        let name = name.into();
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.0 == name) {
            entry.1 = shape;
        } else {
            self.entries.push((name, shape));
        }
    }

    /// 查找已登记的自定义图标；不包含内建图标。
    pub fn get(&self, name: &str) -> Option<&IconShape> {
        self.entries
            .iter()
            .find(|entry| entry.0 == name)
            .map(|entry| &entry.1)
    }

    /// 按名称解析图标：先查登记表，再查内建集合。
    ///
    /// 返回 `None` 表示名称既未登记也不是内建图标；调用方应把它报告为
    /// 未知图标，而不是回退到默认字形。
    pub fn resolve(&self, name: &str) -> Option<IconShape> {
        #[cfg(feature = "builtin-icons")]
        {
            self.get(name)
                .cloned()
                .or_else(|| BuiltinIcon::from_name(name).map(BuiltinIcon::shape))
        }
        #[cfg(not(feature = "builtin-icons"))]
        {
            self.get(name).cloned()
        }
    }

    /// 已登记的自定义图标名称，按登记顺序。
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.0.as_str())
    }

    /// 已登记的自定义图标数量；不含内建图标。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否没有自定义图标。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 一个已放置的图标：字形、目标内容盒与描边宽度。
///
/// 场景按内容盒的较短边等比缩放 `24` 单位设计坐标并居中；[`Self::point`]
/// 给出设计坐标在场景逻辑坐标中的位置，[`Self::stroke_width`] 给出缩放后的
/// 描边宽度。自定义渲染器可以直接读取这些值重放路径。
#[derive(Clone, Debug, PartialEq)]
pub struct IconElement {
    shape: IconShape,
    rect: Rect,
    stroke: f32,
}

impl IconElement {
    pub(crate) fn new(shape: IconShape, rect: Rect, stroke: f32) -> Self {
        Self {
            shape,
            rect,
            stroke,
        }
    }

    /// 图标字形。
    pub const fn shape(&self) -> &IconShape {
        &self.shape
    }

    /// 图标内容盒：元素边框盒去掉边框与内边距，场景坐标。
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// 声明或默认的描边宽度，单位是 24 单位设计坐标。
    pub const fn stroke(&self) -> f32 {
        self.stroke
    }

    /// 设计坐标到逻辑像素的缩放：内容盒较短边除以 24。
    pub fn scale(&self) -> f32 {
        self.rect.width.min(self.rect.height) / ICON_DESIGN_SIZE
    }

    /// 缩放后的描边宽度（逻辑像素）。
    pub fn stroke_width(&self) -> f32 {
        self.stroke * self.scale()
    }

    /// 一个设计坐标点在场景逻辑坐标中的位置。
    ///
    /// 非方形内容盒按较短边等比缩放并居中。
    pub fn point(&self, point: IconPoint) -> Point {
        let scale = self.scale();
        let side = ICON_DESIGN_SIZE * scale;
        let origin_x = self.rect.x + (self.rect.width - side) / 2.0;
        let origin_y = self.rect.y + (self.rect.height - side) / 2.0;
        let x = origin_x + point.x() * scale;
        Point::new(x, origin_y + point.y() * scale)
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
