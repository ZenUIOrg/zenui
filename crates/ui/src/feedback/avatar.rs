//! 无样式部件化 `Avatar` 原语（对齐 `@ui-sdk/core/avatar`）：提供 `Avatar`、`AvatarImage`、
//! `AvatarFallback`、显式 [`AvatarContext`] 与 [`AvatarStatus`]，零内建视觉样式。
//!
//! - 各部件通过显式 [`AvatarStatus`] / [`AvatarContext`] 同步 `data-loading-status`
//!   （`"idle" | "loading" | "loaded" | "error"`）与互斥可见性（严格遵循 ADR-0066，不引入隐式线程上下文）；
//! - `AvatarImage` 在非 `Loaded` 状态自动发布 `aria-hidden="true"` 并经结构隐藏规则脱出布局与绘制；
//! - `AvatarFallback` 在 `Loaded` 状态自动发布 `aria-hidden="true"` 并脱出布局与绘制；
//! - 支持任意 `render: Option<PartRenderer>` 与 `children`，在 `Loading ↔ Loaded ↔ Error` 任意次切换时
//!   不重消费 `FnOnce` 渲染器，也不丢弃子节点状态。

use zenui_macro::{component, view};
use zenui_runtime::{Memo, Read, Signal, memo};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::AttrKey;
use zenui_view::{Children, PartContext, PartRenderer, attr, semantic_label, semantic_state};

use super::require_icon;

/// 头像图像的加载状态（镜像 `@ui-sdk/core/avatar` 的 `AvatarLoadingStatus`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AvatarLoadingStatus {
    /// 尚未提供图像源或处于空闲态（显示回退内容）。
    #[default]
    Idle,
    /// 图像解码或加载中（显示回退内容，隐藏图像叶）。
    Loading,
    /// 图像已就绪（显示图像叶，隐藏回退内容）。
    Loaded,
    /// 图像解码或加载失败（显示回退内容，隐藏图像叶）。
    Error,
}

impl AvatarLoadingStatus {
    /// 全部 4 种加载状态（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 4] = [Self::Idle, Self::Loading, Self::Loaded, Self::Error];

    /// 写入 `data-loading-status` 的规范文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Loading => "loading",
            Self::Loaded => "loaded",
            Self::Error => "error",
        }
    }
}

/// 头像加载状态的静态或响应式读源。
#[derive(Clone, Debug)]
pub enum AvatarStatus {
    /// 静态状态。
    Static(AvatarLoadingStatus),
    /// 响应式 signal；读取注册依赖。
    Signal(Signal<AvatarLoadingStatus>),
    /// 响应式 memo；读取注册依赖。
    Memo(Memo<AvatarLoadingStatus>),
    /// 类型擦除读源。
    Read(Read<AvatarLoadingStatus>),
}

impl Default for AvatarStatus {
    fn default() -> Self {
        Self::Static(AvatarLoadingStatus::Idle)
    }
}

impl AvatarStatus {
    /// 供 `data-loading-status` 使用的字符串读源。
    pub(crate) fn status_attr(&self) -> Read<String> {
        match self {
            Self::Static(status) => Read::Static(status.as_str().to_owned()),
            Self::Signal(signal) => {
                let signal = *signal;
                Read::from(memo(move || signal.get().as_str().to_owned()))
            }
            Self::Memo(value) => {
                let value = *value;
                Read::from(memo(move || value.get().as_str().to_owned()))
            }
            Self::Read(read) => {
                let read = read.clone();
                Read::from(memo(move || {
                    read.clone()
                        .read_once()
                        .unwrap_or(AvatarLoadingStatus::Idle)
                        .as_str()
                        .to_owned()
                }))
            }
        }
    }

    /// 图像是否已就绪（`true` 表示 `Loaded`）。
    pub(crate) fn is_loaded(&self) -> Read<bool> {
        match self {
            Self::Static(status) => Read::Static(*status == AvatarLoadingStatus::Loaded),
            Self::Signal(signal) => {
                let signal = *signal;
                Read::from(memo(move || signal.get() == AvatarLoadingStatus::Loaded))
            }
            Self::Memo(value) => {
                let value = *value;
                Read::from(memo(move || value.get() == AvatarLoadingStatus::Loaded))
            }
            Self::Read(read) => {
                let read = read.clone();
                Read::from(memo(move || {
                    read.clone().read_once().ok() == Some(AvatarLoadingStatus::Loaded)
                }))
            }
        }
    }

    /// 是否应隐藏图像叶（非 `Loaded` 时隐藏）。
    pub(crate) fn image_hidden(&self) -> Read<bool> {
        match self {
            Self::Static(status) => Read::Static(*status != AvatarLoadingStatus::Loaded),
            Self::Signal(signal) => {
                let signal = *signal;
                Read::from(memo(move || signal.get() != AvatarLoadingStatus::Loaded))
            }
            Self::Memo(value) => {
                let value = *value;
                Read::from(memo(move || value.get() != AvatarLoadingStatus::Loaded))
            }
            Self::Read(read) => {
                let read = read.clone();
                Read::from(memo(move || {
                    read.clone().read_once().ok() != Some(AvatarLoadingStatus::Loaded)
                }))
            }
        }
    }

    /// 仅在 `Loaded` 状态下向 `image` 叶发布注册表键 `src`；
    /// `Idle` / `Loading` / `Error` 下发布空串，避免尚未注册或解码失败的图像触发 `UnknownImage`。
    pub(crate) fn image_name(&self, src: String) -> Read<String> {
        match self {
            Self::Static(AvatarLoadingStatus::Loaded) => Read::Static(src),
            Self::Static(_) => Read::Static(String::new()),
            Self::Signal(signal) => {
                let signal = *signal;
                Read::from(memo(move || {
                    if signal.get() == AvatarLoadingStatus::Loaded {
                        src.clone()
                    } else {
                        String::new()
                    }
                }))
            }
            Self::Memo(value) => {
                let value = *value;
                Read::from(memo(move || {
                    if value.get() == AvatarLoadingStatus::Loaded {
                        src.clone()
                    } else {
                        String::new()
                    }
                }))
            }
            Self::Read(read) => {
                let read = read.clone();
                Read::from(memo(move || {
                    if read.clone().read_once().ok() == Some(AvatarLoadingStatus::Loaded) {
                        src.clone()
                    } else {
                        String::new()
                    }
                }))
            }
        }
    }
}

impl From<AvatarLoadingStatus> for AvatarStatus {
    fn from(value: AvatarLoadingStatus) -> Self {
        Self::Static(value)
    }
}

impl From<Signal<AvatarLoadingStatus>> for AvatarStatus {
    fn from(value: Signal<AvatarLoadingStatus>) -> Self {
        Self::Signal(value)
    }
}

impl From<Memo<AvatarLoadingStatus>> for AvatarStatus {
    fn from(value: Memo<AvatarLoadingStatus>) -> Self {
        Self::Memo(value)
    }
}

impl From<Read<AvatarLoadingStatus>> for AvatarStatus {
    fn from(value: Read<AvatarLoadingStatus>) -> Self {
        Self::Read(value)
    }
}

/// 显式类型化头像上下文：用于在 `Avatar`、`AvatarImage` 与 `AvatarFallback` 之间共享加载状态。
#[derive(Clone, Debug, Default)]
pub struct AvatarContext {
    status: AvatarStatus,
}

impl AvatarContext {
    /// 以静态或响应式状态源构造头像上下文。
    pub fn new(status: impl Into<AvatarStatus>) -> Self {
        Self {
            status: status.into(),
        }
    }

    /// 静态 `Idle` 上下文（仅展示回退内容）。
    pub fn idle() -> Self {
        Self::new(AvatarLoadingStatus::Idle)
    }

    /// 静态 `Loaded` 上下文（图像已就绪）。
    pub fn loaded() -> Self {
        Self::new(AvatarLoadingStatus::Loaded)
    }

    /// 取出共享的加载状态读源。
    pub fn status(&self) -> AvatarStatus {
        self.status.clone()
    }
}

impl From<AvatarContext> for AvatarStatus {
    fn from(value: AvatarContext) -> Self {
        value.status
    }
}

impl From<&AvatarContext> for AvatarStatus {
    fn from(value: &AvatarContext) -> Self {
        value.status.clone()
    }
}

/// 从名称推导 1–2 个首字母：首词与末词的首字符，按 Unicode 大写；单个词或 CJK 只取首字符。
#[must_use]
pub fn avatar_initials(name: &str) -> String {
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

/// 根容器上的结构互斥规则：当同级存在 `Loaded` 的 `AvatarImage` 时自动隐藏同级 `AvatarFallback`，
/// 使静态 `<Avatar><AvatarImage src="..." /><AvatarFallback>...</AvatarFallback></Avatar>` 即使
/// 未显式共享 `status` 也不会同时展示图像与回退内容（不含任何视觉样式）。
fn root_visibility_sheet() -> &'static Sheet {
    crate::ui_recipe!(
        "[&>[data-avatar-part=image][data-loading-status=loaded]~[data-avatar-part=fallback]]:hidden! [&>[data-avatar-part=fallback]:has(+[data-avatar-part=image][data-loading-status=loaded])]:hidden!"
    )
}

/// 非 `Loaded` 状态下从布局/绘制中隐藏图像叶的结构规则（不含视觉样式）。
fn image_visibility_sheet() -> &'static Sheet {
    crate::ui_recipe!(
        "data-[loading-status=idle]:hidden! data-[loading-status=loading]:hidden! data-[loading-status=error]:hidden!"
    )
}

/// `Loaded` 状态下从布局/绘制中隐藏回退内容的结构规则（不含视觉样式）。
fn fallback_visibility_sheet() -> &'static Sheet {
    crate::ui_recipe!("data-[loading-status=loaded]:hidden!")
}

/// 无样式 `Avatar` 根部件：发布 `data-loading-status` 并承载图像与回退子节点。
#[component(root = ::zenui_runtime)]
pub fn Avatar(
    #[optional] status: Option<AvatarStatus>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let status = status.unwrap_or_default();
    let mut part = PartContext::new()
        .attr(attr("data-loading-status", status.status_attr()))
        .sheet(root_visibility_sheet());
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 无样式 `AvatarImage` 部件：绑定注册表图像键 `src`，仅在 `Loaded` 状态可见并参与辅助功能树。
///
/// 空白 `src` 在挂载期返回 `MountError::Component("AvatarImage")`。独立使用且未传 `status` 时
/// 默认视为 `AvatarLoadingStatus::Loaded`；与 `AvatarFallback` 配合时传入共享的 `Signal` 或
/// [`AvatarContext`] 即可在 `Loading`/`Loaded`/`Error` 间无缝切换。
#[component(root = ::zenui_runtime)]
pub fn AvatarImage(
    src: impl Into<String>,
    #[optional] alt: Option<String>,
    #[optional] status: Option<AvatarStatus>,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let src = src.into();
    require_icon(&src, "AvatarImage")?;
    let status = status.unwrap_or(AvatarStatus::Static(AvatarLoadingStatus::Loaded));
    let mut part = PartContext::new()
        .attr(attr("data-avatar-part", "image"))
        .attr(attr("name", status.image_name(src)))
        .attr(attr("data-loading-status", status.status_attr()))
        .attr(semantic_state(AttrKey::AriaHidden, status.image_hidden()))
        .sheet(image_visibility_sheet());
    if let Some(alt) = alt.filter(|text| !text.trim().is_empty()) {
        part = part.attr(semantic_label(Read::Static(alt)));
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <image part={part} /> }
}

/// 无样式 `AvatarFallback` 部件：仅在非 `Loaded` 状态可见（`Idle`/`Loading`/`Error`），
/// 图像就绪后自动隐藏并退出辅助功能树。
#[component(root = ::zenui_runtime)]
pub fn AvatarFallback(
    #[optional] status: Option<AvatarStatus>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let status = status.unwrap_or_default();
    let mut part = PartContext::new()
        .attr(attr("data-avatar-part", "fallback"))
        .attr(attr("data-loading-status", status.status_attr()))
        .attr(semantic_state(AttrKey::AriaHidden, status.is_loaded()))
        .sheet(fallback_visibility_sheet());
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}
