//! `Avatar`：圆形图像与首字母/图标回退。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::Read;
use zenui_style::StyleDeclaration;
use zenui_style::vocabulary::Role;
use zenui_view::{PlanNode, attr, semantic_label, semantic_role, styled_element};

use super::{parse_table, require_icon, require_label};

/// 头像的尺寸档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AvatarSize {
    /// 24×24 逻辑点。
    Small,
    /// 32×32 逻辑点，默认。
    #[default]
    Medium,
    /// 40×40 逻辑点。
    Large,
    /// 48×48 逻辑点。
    XLarge,
}

impl AvatarSize {
    const fn index(self) -> usize {
        match self {
            Self::Small => 0,
            Self::Medium => 1,
            Self::Large => 2,
            Self::XLarge => 3,
        }
    }
}

/// 图像在圆形内容盒内的适配方式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AvatarFit {
    /// 等比铺满并裁剪，默认。
    #[default]
    Cover,
    /// 等比完整放入。
    Contain,
    /// 拉伸到内容盒。
    Fill,
    /// 保持自然尺寸并裁剪。
    None,
    /// 比内容盒小时保持自然尺寸，否则等比放入。
    ScaleDown,
}

/// `Avatar` 的图像、回退内容与尺寸。
///
/// `image` 是当前场景图像注册表里的内容名；命名图像缺失时由场景绘制自己的
/// 占位，组件不读取像素、不解码，也不在 UI 线程等待。`initials` 覆盖从
/// `name` 推导的首字母；`fallback_icon` 优先于首字母，适合没有姓名的账号。
#[derive(Clone, Debug, Default)]
pub struct AvatarOptions {
    size: AvatarSize,
    fit: AvatarFit,
    image: Option<&'static str>,
    initials: Option<String>,
    fallback_icon: Option<&'static str>,
}

impl AvatarOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置尺寸。
    #[must_use]
    pub fn size(mut self, size: AvatarSize) -> Self {
        self.size = size;
        self
    }

    /// 设置图像适配方式；只在提供了 `image` 时生效。
    #[must_use]
    pub fn fit(mut self, fit: AvatarFit) -> Self {
        self.fit = fit;
        self
    }

    /// 使用注册表中的命名图像；组件只发布 `image` 叶节点。
    #[must_use]
    pub fn image(mut self, image: &'static str) -> Self {
        self.image = Some(image);
        self
    }

    /// 覆盖从名称推导的首字母。
    #[must_use]
    pub fn initials(mut self, initials: impl Into<String>) -> Self {
        self.initials = Some(initials.into());
        self
    }

    /// 用内建或注册图标代替首字母。
    #[must_use]
    pub fn fallback_icon(mut self, icon: &'static str) -> Self {
        self.fallback_icon = Some(icon);
        self
    }
}

/// 用户或对象的圆形头像。
///
/// `name` 是必需的可访问名称，也是首字母回退的来源。有图像时发布一个
/// 装饰性的 `image` 叶节点（组件不做解码）；否则依次使用显式首字母、从名称
/// 推导的首字母或显式回退图标。容器发布 `image` 角色与名称，因此 UIA 看到
/// 的是带名称的 Image 控制类型，内部叶节点不重复播报。
///
/// 首字母取首个词与末个词的首字符并大写；单个词只取首字符，CJK 名称因此
/// 保持一个字符。名称或图像名称为空白在挂载期拒绝。
#[component(root = ::zenui_runtime)]
pub fn Avatar(name: impl Into<String>, options: AvatarOptions) -> MountResult<MountPlan> {
    let name = name.into();
    require_label(&name, "Avatar")?;
    if let Some(image) = options.image {
        require_icon(image, "Avatar")?;
    }
    if let Some(icon) = options.fallback_icon {
        require_icon(icon, "Avatar")?;
    }
    let attrs = vec![
        semantic_role(Role::Image),
        semantic_label(Read::Static(name.clone())),
    ];
    let children = if let Some(image) = options.image {
        vec![styled_element(
            "image",
            vec![attr("name", image)],
            image_styles(options.fit),
            Vec::new(),
            Vec::new(),
        )]
    } else if let Some(icon) = options.fallback_icon {
        vec![styled_element(
            "icon",
            vec![attr("name", icon)],
            fallback_icon_styles(options.size),
            Vec::new(),
            Vec::new(),
        )]
    } else {
        let initials = options
            .initials
            .filter(|initials| !initials.trim().is_empty())
            .unwrap_or_else(|| initials_of(&name));
        // 首字母直接作为容器的文本叶：颜色与字号从容器继承，辅助功能树不会
        // 多出一个重复的文本节点，名称仍只来自容器上的 `name`。
        vec![PlanNode::Text(Read::Static(initials))]
    };
    let element = styled_element(
        "view",
        attrs,
        container_styles(options.size),
        Vec::new(),
        children,
    );
    Ok(MountPlan::new(vec![element]))
}

/// 从名称推导 1–2 个首字母：首词与末词的首字符，按 Unicode 大写。
pub(super) fn initials_of(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = words.first().and_then(|word| word.chars().next());
    let last = words
        .last()
        .filter(|_| words.len() > 1)
        .and_then(|word| word.chars().next());
    let mut initials = String::new();
    for character in first.into_iter().chain(last) {
        initials.extend(character.to_uppercase());
        if initials.chars().count() >= 2 {
            break;
        }
    }
    initials
}

fn container_styles(size: AvatarSize) -> &'static [StyleDeclaration] {
    CONTAINER_STYLES[size.index()].as_slice()
}

fn fallback_icon_styles(size: AvatarSize) -> &'static [StyleDeclaration] {
    FALLBACK_ICON_STYLES[size.index()].as_slice()
}

fn image_styles(fit: AvatarFit) -> &'static [StyleDeclaration] {
    let index = match fit {
        AvatarFit::Cover => 0,
        AvatarFit::Contain => 1,
        AvatarFit::Fill => 2,
        AvatarFit::None => 3,
        AvatarFit::ScaleDown => 4,
    };
    IMAGE_STYLES[index].as_slice()
}

const CONTAINER_COMMON: &str =
    "rounded-full overflow-hidden bg-control text-default items-center justify-center font-medium";

/// 行按尺寸；字号与直径一起放大，首字母文本直接继承容器的字号与文本色。
const CONTAINER_TABLE: [[&str; 4]; 1] = [[
    "w-6 h-6 text-xs",
    "w-8 h-8 text-sm",
    "w-10 h-10 text-base",
    "w-12 h-12 text-lg",
]];

const FALLBACK_ICON_TABLE: [[&str; 4]; 1] = [["w-4 h-4", "w-4 h-4", "w-6 h-6", "w-6 h-6"]];

/// 行按 [`AvatarFit`]；图像铺满圆形内容盒。
const IMAGE_TABLE: [[&str; 1]; 5] = [
    ["w-full h-full rounded-full object-cover"],
    ["w-full h-full rounded-full object-contain"],
    ["w-full h-full rounded-full object-fill"],
    ["w-full h-full rounded-full object-none"],
    ["w-full h-full rounded-full object-scale-down"],
];

static CONTAINER_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> =
    LazyLock::new(|| parse_table(&CONTAINER_TABLE, CONTAINER_COMMON));
static FALLBACK_ICON_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> =
    LazyLock::new(|| parse_table(&FALLBACK_ICON_TABLE, ""));
static IMAGE_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> =
    LazyLock::new(|| parse_table(&IMAGE_TABLE, ""));
