//! 滚动视图组件：带覆盖式滚动条的可复用滚动容器。
//!
//! `ScrollView` 把任意内容放进一个逐轴声明溢出的视口。组件不拥有滚动偏移：
//! 偏移、夹取、滚动条几何、显露与 UIA 百分比都由宿主持有的 presentation
//! 状态和场景派生（ADR-0048）。因此滚轮、键盘翻页、滚动条拖动、焦点/caret
//! 显露与 UIA Scroll 都走引擎的同一条路径，组件只决定轴、滚动条宽度、
//! 视口尺寸与语义角色。
//!
//! 组件不提供受控偏移或 `on_scroll`：运行时没有宿主到业务的滚动通知，
//! 另存一份偏移会形成第二个权威。需要程序化显露时，对子元素或
//! [`ScrollViewOptions::control`] 绑定的视口引用调用 `scroll_into_view`。

mod mount;
mod props;

#[cfg(test)]
mod tests;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_view::Children;

use mount::mount_scroll_view;

pub use props::{ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};

/// 带覆盖式滚动条的滚动视口。
///
/// `label` 是视口的可访问名称，必填且不能为空；视口角色是 `scrollview`
/// （UIA Pane），内容溢出时引擎在它上面发布 `ScrollPattern`，后代发布
/// `ScrollItem`。`options` 决定可滚动轴、滚动条宽度、视口尺寸与是否可聚焦；
/// `children` 是滚动内容。
///
/// 视口要产生滚动，必须有一个受限的尺寸：用 [`ScrollViewOptions::height`] /
/// [`ScrollViewOptions::width`] 固定视口，或用 `max_height` / `max_width`
/// 让视口随内容收缩并在上界处裁剪。没有尺寸上界时视口与内容同高，不会
/// 溢出。内容高于视口时，`overflow-auto` 才显示覆盖式滚动条。
///
/// 滚轮与键盘翻页由宿主处理：滚轮沿指针下的滚动链由内到外应用；
/// `PageUp` / `PageDown` / `Home` / `End` 作用于焦点元素祖先链上最近的
/// 垂直可滚动容器。视口默认可聚焦，因此没有可聚焦子节点时也能用键盘
/// 滚动；内容已有可聚焦控件时可以用 [`ScrollViewOptions::focusable`]
/// 去掉额外的 Tab stop。
///
/// 偏移由宿主持有，组件不暴露受控偏移或滚动回调。焦点变化时宿主自动把
/// 目标显露到视口内；`ElementRef::scroll_into_view` 走同一条显露路径。
/// 水平轴在 RTL 下由引擎镜像滚动条与偏移语义，组件不需要方向选项。
///
/// # Errors
///
/// 空 `label` 或负的尺寸选项返回 [`MountError::Component`](zenui_runtime::MountError)。
#[component(root = ::zenui_runtime)]
pub fn ScrollView(
    label: impl Into<String>,
    options: ScrollViewOptions,
    children: Children,
) -> MountResult<MountPlan> {
    let label = label.into();
    if label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("ScrollView"));
    }
    mount_scroll_view(label, options, children)
}
