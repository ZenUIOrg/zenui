//! `Image`：注册表图像与解码资产内容的展示叶。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{Memo, Once, Read, Signal};
use zenui_style::vocabulary::AttrKey;
use zenui_style::{
    ImageAlignX, ImageAlignY, Length, ObjectFit, StyleDeclaration, parse_class_literal,
};
use zenui_view::{IntoText, attr, semantic_state, style_height, style_width, styled_element};

use crate::control::BoolProp;

use super::require_label;

/// 图像内容的来源。
///
/// 名称是场景 `ImageRegistry` 的稳定键；内容身份是解码资产的 Copy handle
/// 数值。两者都只描述“选哪份像素”，不携带像素、路径或平台句柄，组件不解码
/// 也不在 UI 线程等待。
#[derive(Clone, Debug)]
pub enum ImageSource {
    /// 当前场景注册表中的名称；空名称是“尚未加载”的占位。
    Name(Read<String>),
    /// 解码资产的内容身份数值，来自该资产的 Copy handle。
    Handle(u64),
}

impl ImageSource {
    /// 按场景注册表名称选择内容；接受字面量、`once`、signal 与 memo 读源。
    pub fn name(name: impl IntoText) -> Self {
        Self::Name(name.into_text())
    }

    /// 按解码资产的内容身份选择内容；数值取自资产 `handle` 的 `id`。
    ///
    /// 资产仍需登记到场景的 `ImageRegistry`；内容身份只替代字符串引用，
    /// 不携带像素。登记表替换同名条目后旧身份不再命中。
    pub const fn handle(id: u64) -> Self {
        Self::Handle(id)
    }
}

impl From<&'static str> for ImageSource {
    fn from(name: &'static str) -> Self {
        Self::Name(Read::Static(name.to_owned()))
    }
}

impl From<Read<String>> for ImageSource {
    fn from(name: Read<String>) -> Self {
        Self::Name(name)
    }
}

impl From<Signal<String>> for ImageSource {
    fn from(name: Signal<String>) -> Self {
        Self::Name(Read::from(name))
    }
}

impl From<Memo<String>> for ImageSource {
    fn from(name: Memo<String>) -> Self {
        Self::Name(Read::from(name))
    }
}

impl From<Once<String>> for ImageSource {
    fn from(name: Once<String>) -> Self {
        Self::Name(Read::from(name))
    }
}

impl From<Once<&'static str>> for ImageSource {
    fn from(name: Once<&'static str>) -> Self {
        Self::Name(name.into_text())
    }
}

/// 图像圆角裁剪档位。
///
/// 圆角只影响绘制裁剪，不改变布局、命中、damage 或辅助功能边界；取值映射
/// 到主题的圆角 token。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImageRadius {
    /// 不做圆角裁剪，默认。
    #[default]
    None,
    /// 小圆角。
    Small,
    /// 中圆角。
    Medium,
    /// 大圆角。
    Large,
    /// 胶囊或圆形裁剪；适合头像一类正圆内容。
    Full,
}

impl ImageRadius {
    const fn index(self) -> usize {
        match self {
            Self::None => 0,
            Self::Small => 1,
            Self::Medium => 2,
            Self::Large => 3,
            Self::Full => 4,
        }
    }
}

/// `Image` 的适配、放置、尺寸与状态。
///
/// 未声明的尺寸使用解码后的像素固有尺寸（一个图像像素对应一个逻辑点）；
/// 声明宽高只改内容盒，不改变 fit。`failed` 表示应用侧解码或加载失败：
/// 组件仍发布同一个图像叶，并带 `invalid` 语义状态，场景据此绘制占位；
/// 如果该内容仍登记在注册表中，占位沿用它的固有尺寸，避免布局跳动。
#[derive(Clone, Debug)]
pub struct ImageOptions {
    fit: ObjectFit,
    align_x: ImageAlignX,
    align_y: ImageAlignY,
    radius: ImageRadius,
    width: Option<Length>,
    height: Option<Length>,
    failed: BoolProp,
    decorative: bool,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self {
            fit: ObjectFit::default(),
            align_x: ImageAlignX::default(),
            align_y: ImageAlignY::default(),
            radius: ImageRadius::default(),
            width: None,
            height: None,
            failed: BoolProp::from(false),
            decorative: false,
        }
    }
}

impl ImageOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置缩放方式；默认 `Contain`。
    #[must_use]
    pub fn fit(mut self, fit: ObjectFit) -> Self {
        self.fit = fit;
        self
    }

    /// 设置水平放置；`Start`/`End` 随方向翻转，`Left`/`Right` 是物理边。
    #[must_use]
    pub fn align_x(mut self, align: ImageAlignX) -> Self {
        self.align_x = align;
        self
    }

    /// 设置垂直放置。
    #[must_use]
    pub fn align_y(mut self, align: ImageAlignY) -> Self {
        self.align_y = align;
        self
    }

    /// 设置圆角裁剪档位。
    #[must_use]
    pub fn radius(mut self, radius: ImageRadius) -> Self {
        self.radius = radius;
        self
    }

    /// 声明内容盒宽度；接受逻辑点、em 与百分比。
    #[must_use]
    pub fn width(mut self, width: Length) -> Self {
        self.width = Some(width);
        self
    }

    /// 声明内容盒高度。
    #[must_use]
    pub fn height(mut self, height: Length) -> Self {
        self.height = Some(height);
        self
    }

    /// 标记解码或加载失败；图像叶保留声明尺寸并绘制占位。
    #[must_use]
    pub fn failed(mut self, failed: impl Into<BoolProp>) -> Self {
        self.failed = failed.into();
        self
    }

    /// 把图像标记为装饰性：不发布替代文本，辅助功能树整体跳过。
    #[must_use]
    pub fn decorative(mut self) -> Self {
        self.decorative = true;
        self
    }
}

/// 一张已解码图像。
///
/// `alt` 是替代文本，也是辅助技术名称（`label` 之后的第二来源）；非空校验
/// 在挂载期完成，装饰图像改用 [`ImageOptions::decorative`] 显式声明并忽略
/// `alt`。组件只发布一个 `image` 叶节点：像素解码与注册表登记由应用在 UI
/// 线程之外完成，组件本身不读取像素、不解码、不等待。
///
/// 加载状态由空的 `source` 表达：注册表尚无该内容时叶节点绘制 64×64 的
/// 占位盒（有声明尺寸时使用声明盒）。解码失败时用 [`ImageOptions::failed`]
/// 标记 `invalid` 状态，占位与就绪使用同一个元素与声明盒，因此状态切换不会
/// 改变布局。圆角、fit 与对齐只影响绘制，命中与辅助功能边界来自同一份
/// 场景几何。
#[component(root = ::zenui_runtime)]
pub fn Image(
    source: impl Into<ImageSource>,
    alt: impl Into<String>,
    options: ImageOptions,
) -> MountResult<MountPlan> {
    let alt = alt.into();
    if !options.decorative {
        require_label(&alt, "Image")?;
    }
    let mut attrs = Vec::with_capacity(3);
    match source.into() {
        ImageSource::Name(name) => attrs.push(attr("name", name)),
        ImageSource::Handle(id) => attrs.push(attr("handle", Read::Static(id.to_string()))),
    }
    if !options.decorative {
        attrs.push(attr("alt", Read::Static(alt)));
    }
    attrs.push(semantic_state(AttrKey::Invalid, options.failed.as_read()));
    let mut inline = Vec::with_capacity(2);
    if let Some(width) = options.width {
        inline.push(style_width(Read::Static(width)));
    }
    if let Some(height) = options.height {
        inline.push(style_height(Read::Static(height)));
    }
    let element = styled_element(
        "image",
        attrs,
        image_styles(
            options.fit,
            options.align_x,
            options.align_y,
            options.radius,
        ),
        inline,
        Vec::new(),
    );
    Ok(MountPlan::new(vec![element]))
}

fn image_styles(
    fit: ObjectFit,
    align_x: ImageAlignX,
    align_y: ImageAlignY,
    radius: ImageRadius,
) -> &'static [StyleDeclaration] {
    let index = (fit_index(fit) * ALIGN_COUNT + align_index(align_x, align_y)) * RADIUS_COUNT
        + radius.index();
    IMAGE_STYLES[index].as_slice()
}

const FIT_COUNT: usize = 5;
const ALIGN_COUNT: usize = 15;
const RADIUS_COUNT: usize = 5;

const FITS: [ObjectFit; FIT_COUNT] = [
    ObjectFit::Contain,
    ObjectFit::Cover,
    ObjectFit::Fill,
    ObjectFit::None,
    ObjectFit::ScaleDown,
];

const ALIGNS_X: [ImageAlignX; 5] = [
    ImageAlignX::Start,
    ImageAlignX::Center,
    ImageAlignX::End,
    ImageAlignX::Left,
    ImageAlignX::Right,
];

const ALIGNS_Y: [ImageAlignY; 3] = [ImageAlignY::Start, ImageAlignY::Center, ImageAlignY::End];

const RADII: [ImageRadius; RADIUS_COUNT] = [
    ImageRadius::None,
    ImageRadius::Small,
    ImageRadius::Medium,
    ImageRadius::Large,
    ImageRadius::Full,
];

const fn fit_index(fit: ObjectFit) -> usize {
    match fit {
        ObjectFit::Contain => 0,
        ObjectFit::Cover => 1,
        ObjectFit::Fill => 2,
        ObjectFit::None => 3,
        ObjectFit::ScaleDown => 4,
    }
}

const fn align_index(align_x: ImageAlignX, align_y: ImageAlignY) -> usize {
    let x = match align_x {
        ImageAlignX::Start => 0,
        ImageAlignX::Center => 1,
        ImageAlignX::End => 2,
        ImageAlignX::Left => 3,
        ImageAlignX::Right => 4,
    };
    let y = match align_y {
        ImageAlignY::Start => 0,
        ImageAlignY::Center => 1,
        ImageAlignY::End => 2,
    };
    x * 3 + y
}

fn fit_class(fit: ObjectFit) -> &'static str {
    match fit {
        ObjectFit::Contain => "object-contain",
        ObjectFit::Cover => "object-cover",
        ObjectFit::Fill => "object-fill",
        ObjectFit::None => "object-none",
        ObjectFit::ScaleDown => "object-scale-down",
    }
}

/// `object-center` 同时重置两轴；先它之后再用单轴 token 覆盖另一轴。
fn align_classes(align_x: ImageAlignX, align_y: ImageAlignY) -> Vec<&'static str> {
    let x = match align_x {
        ImageAlignX::Start => "object-start",
        ImageAlignX::Center => "",
        ImageAlignX::End => "object-end",
        ImageAlignX::Left => "object-left",
        ImageAlignX::Right => "object-right",
    };
    let y = match align_y {
        ImageAlignY::Start => "object-top",
        ImageAlignY::Center => "",
        ImageAlignY::End => "object-bottom",
    };
    let mut classes = Vec::with_capacity(2);
    if x.is_empty() || y.is_empty() {
        classes.push("object-center");
    }
    if !x.is_empty() {
        classes.push(x);
    }
    if !y.is_empty() {
        classes.push(y);
    }
    classes
}

/// 解析一个内部 class 片段；片段是 `'static` 字面量。
fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal image class literal {classes:?}: {errors:?}")
    })
}

fn radius_class(radius: ImageRadius) -> &'static str {
    match radius {
        ImageRadius::None => "rounded-none",
        ImageRadius::Small => "rounded-sm",
        ImageRadius::Medium => "rounded-md",
        ImageRadius::Large => "rounded-lg",
        ImageRadius::Full => "rounded-full",
    }
}

static IMAGE_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> = LazyLock::new(|| {
    let mut rows = Vec::with_capacity(FIT_COUNT * ALIGN_COUNT * RADIUS_COUNT);
    for fit in FITS {
        for align_x in ALIGNS_X {
            for align_y in ALIGNS_Y {
                let fit_declarations = parsed(fit_class(fit));
                let align_declarations: Vec<StyleDeclaration> = align_classes(align_x, align_y)
                    .into_iter()
                    .flat_map(parsed)
                    .collect();
                for radius in RADII {
                    let mut declarations = fit_declarations.clone();
                    declarations.extend(align_declarations.iter().copied());
                    declarations.extend(parsed(radius_class(radius)));
                    rows.push(declarations);
                }
            }
        }
    }
    rows
});
