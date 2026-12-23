//! `Image`：注册表图像与解码资产内容的展示叶。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{Memo, Once, Read, Signal};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::AttrKey;
use zenui_style::{ImageAlignX, ImageAlignY, Length, ObjectFit};
use zenui_view::{IntoText, attr, semantic_state, style_css};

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
        inline.push(style_css("width", width));
    }
    if let Some(height) = options.height {
        inline.push(style_css("height", height));
    }
    let element = crate::ui_element(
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
) -> [&'static Sheet; 3] {
    let fit_sheet = match fit {
        ObjectFit::Contain => crate::ui_recipe!("object-contain"),
        ObjectFit::Cover => crate::ui_recipe!("object-cover"),
        ObjectFit::Fill => crate::ui_recipe!("object-fill"),
        ObjectFit::None => crate::ui_recipe!("object-none"),
        ObjectFit::ScaleDown => crate::ui_recipe!("object-scale-down"),
    };
    let align_sheet = match (align_x, align_y) {
        (ImageAlignX::Center, ImageAlignY::Center) => crate::ui_recipe!("object-center"),
        (ImageAlignX::Center, ImageAlignY::Start) => crate::ui_recipe!("object-top"),
        (ImageAlignX::Center, ImageAlignY::End) => crate::ui_recipe!("object-bottom"),
        (ImageAlignX::Left, ImageAlignY::Center) => crate::ui_recipe!("object-left"),
        (ImageAlignX::Left, ImageAlignY::Start) => crate::ui_recipe!("object-left-top"),
        (ImageAlignX::Left, ImageAlignY::End) => crate::ui_recipe!("object-left-bottom"),
        (ImageAlignX::Right, ImageAlignY::Center) => crate::ui_recipe!("object-right"),
        (ImageAlignX::Right, ImageAlignY::Start) => crate::ui_recipe!("object-right-top"),
        (ImageAlignX::Right, ImageAlignY::End) => crate::ui_recipe!("object-right-bottom"),
        (ImageAlignX::Start, ImageAlignY::Center) => {
            crate::ui_recipe!("ltr:object-left rtl:object-right")
        }
        (ImageAlignX::Start, ImageAlignY::Start) => {
            crate::ui_recipe!("ltr:object-left-top rtl:object-right-top")
        }
        (ImageAlignX::Start, ImageAlignY::End) => {
            crate::ui_recipe!("ltr:object-left-bottom rtl:object-right-bottom")
        }
        (ImageAlignX::End, ImageAlignY::Center) => {
            crate::ui_recipe!("ltr:object-right rtl:object-left")
        }
        (ImageAlignX::End, ImageAlignY::Start) => {
            crate::ui_recipe!("ltr:object-right-top rtl:object-left-top")
        }
        (ImageAlignX::End, ImageAlignY::End) => {
            crate::ui_recipe!("ltr:object-right-bottom rtl:object-left-bottom")
        }
    };
    let radius_sheet = match radius {
        ImageRadius::None => crate::ui_recipe!("rounded-none"),
        ImageRadius::Small => crate::ui_recipe!("rounded-sm"),
        ImageRadius::Medium => crate::ui_recipe!("rounded-md"),
        ImageRadius::Large => crate::ui_recipe!("rounded-lg"),
        ImageRadius::Full => crate::ui_recipe!("rounded-full"),
    };
    [fit_sheet, align_sheet, radius_sheet]
}
