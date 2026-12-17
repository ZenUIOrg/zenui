//! `Avatar`：圆形图像与首字母/图标回退。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{Memo, Read, Signal, memo};
use zenui_style::StyleDeclaration;
use zenui_style::vocabulary::Role;
use zenui_view::{
    ChildrenFactory, PlanNode, attr, semantic_label, semantic_role, show, styled_element,
};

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

/// 头像图像的加载状态。
///
/// `Loading` 与 `Failed` 都显示首字母或回退图标；图像只在 `Ready` 时发布。
/// 状态只改变容器内容，不改变头像尺寸或名称。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AvatarImageState {
    /// 解码或加载中：显示回退内容，避免空白圆框。
    Loading,
    /// 就绪：显示注册表中的命名图像，默认。
    #[default]
    Ready,
    /// 解码或加载失败：回到首字母或回退图标。
    Failed,
}

/// 头像图像状态的读源：静态值、响应式 signal 或 memo。
///
/// 状态变化走条件分支替换：新分支先挂载并预刷新，成功后才释放旧分支，
/// 因此图像与回退内容之间不会出现空白帧。
#[derive(Clone, Debug)]
pub enum AvatarImageStateProp {
    /// 静态状态。
    Static(AvatarImageState),
    /// 响应式 signal；读取注册依赖。
    Signal(Signal<AvatarImageState>),
    /// 响应式 memo；读取注册依赖。
    Memo(Memo<AvatarImageState>),
}

impl Default for AvatarImageStateProp {
    fn default() -> Self {
        Self::Static(AvatarImageState::Ready)
    }
}

impl AvatarImageStateProp {
    fn ready_read(&self) -> Read<bool> {
        match self {
            Self::Static(state) => Read::Static(*state == AvatarImageState::Ready),
            Self::Signal(signal) => {
                let signal = *signal;
                Read::from(memo(move || signal.get() == AvatarImageState::Ready))
            }
            Self::Memo(value) => {
                let value = *value;
                Read::from(memo(move || value.get() == AvatarImageState::Ready))
            }
        }
    }
}

impl From<AvatarImageState> for AvatarImageStateProp {
    fn from(value: AvatarImageState) -> Self {
        Self::Static(value)
    }
}

impl From<Signal<AvatarImageState>> for AvatarImageStateProp {
    fn from(value: Signal<AvatarImageState>) -> Self {
        Self::Signal(value)
    }
}

impl From<Memo<AvatarImageState>> for AvatarImageStateProp {
    fn from(value: Memo<AvatarImageState>) -> Self {
        Self::Memo(value)
    }
}

/// `Avatar` 的图像、回退内容、尺寸与加载状态。
///
/// `image` 是当前场景图像注册表里的内容名；组件不读取像素、不解码，也不在
/// UI 线程等待。`initials` 覆盖从 `name` 推导的首字母；`fallback_icon`
/// 优先于首字母，适合没有姓名的账号。`image_state` 决定显示图像还是回退
/// 内容；加载与失败都回到同一份回退，尺寸保持不变。
#[derive(Clone, Debug, Default)]
pub struct AvatarOptions {
    size: AvatarSize,
    fit: AvatarFit,
    image: Option<&'static str>,
    initials: Option<String>,
    fallback_icon: Option<&'static str>,
    image_state: AvatarImageStateProp,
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

    /// 设置图像加载状态；加载与失败回退到首字母或回退图标。
    ///
    /// 只有提供了 `image` 时生效。状态接受静态值、`Signal` 或 `Memo`，同一
    /// 个头像可以随解码完成切换内容，不需要重新挂载组件。
    #[must_use]
    pub fn image_state(mut self, state: impl Into<AvatarImageStateProp>) -> Self {
        self.image_state = state.into();
        self
    }
}

/// 用户或对象的圆形头像。
///
/// `name` 是必需的可访问名称，也是首字母回退的来源。图像就绪时发布一个
/// 装饰性的 `image` 叶节点（组件不做解码）；加载中、解码失败或没有图像时
/// 依次使用显式首字母、从名称推导的首字母或显式回退图标。状态分支替换先
/// 挂载新分支再释放旧分支，不经过空白帧。容器始终发布 `image` 角色与名称，
/// 因此 UIA 看到的是带名称的 Image 控制类型，内部叶节点不重复播报。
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
    let fallback = match options.fallback_icon {
        Some(icon) => AvatarFallback::Icon(icon),
        None => AvatarFallback::Initials(
            options
                .initials
                .filter(|initials| !initials.trim().is_empty())
                .unwrap_or_else(|| initials_of(&name)),
        ),
    };
    let size = options.size;
    let children = if let Some(image) = options.image {
        let fit = options.fit;
        let image_branch: ChildrenFactory =
            (move || Ok(MountPlan::new(vec![image_node(image, fit)]))).into();
        let fallback_branch: ChildrenFactory =
            (move || Ok(MountPlan::new(vec![fallback_node(fallback.clone(), size)]))).into();
        vec![show(
            options.image_state.ready_read(),
            image_branch,
            Some(fallback_branch),
        )]
    } else {
        vec![fallback_node(fallback, size)]
    };
    let element = styled_element("view", attrs, container_styles(size), Vec::new(), children);
    Ok(MountPlan::new(vec![element]))
}

/// 没有图像或图像尚未就绪时显示的内容。
#[derive(Clone, Debug)]
enum AvatarFallback {
    /// 内建或注册图标。
    Icon(&'static str),
    /// 首字母文本；作为容器的直接文本叶，不新增文本元素。
    Initials(String),
}

/// 图像叶；圆形内容盒与名称仍由容器拥有，叶节点保持装饰性。
fn image_node(name: &'static str, fit: AvatarFit) -> PlanNode {
    styled_element(
        "image",
        vec![attr("name", name)],
        image_styles(fit),
        Vec::new(),
        Vec::new(),
    )
}

fn fallback_node(fallback: AvatarFallback, size: AvatarSize) -> PlanNode {
    match fallback {
        AvatarFallback::Icon(name) => styled_element(
            "icon",
            vec![attr("name", name)],
            fallback_icon_styles(size),
            Vec::new(),
            Vec::new(),
        ),
        // 首字母直接作为容器的文本叶：颜色与字号从容器继承，辅助功能树不会
        // 多出一个重复的文本节点，名称仍只来自容器上的 `name`。
        AvatarFallback::Initials(initials) => PlanNode::Text(Read::Static(initials)),
    }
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

const CONTAINER_COMMON: &str = "flex rounded-full overflow-hidden bg-control text-default items-center justify-center font-medium";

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
