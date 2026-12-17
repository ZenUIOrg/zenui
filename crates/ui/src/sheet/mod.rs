//! 边缘面板组件：模态 `Sheet` 与非模态/模态 `Drawer`。
//!
//! 两个组件都是 C05 弹层栈的适配器：控制器拥有打开状态与唯一一次
//! `Close`，组件只渲染铺满窗口的框架、模态背板（或非模态 dismiss 层）与
//! 贴边面板。框架发布 `dialog` 角色：模态面板同时发布 `modal={true}`，
//! B07 因此接管 Tab 循环、背景 inert、窗口级滚动阻止与关闭后的焦点恢复；
//! 非模态面板发布 `modal={false}`，页面在面板之外继续接收指针与键盘输入，
//! Tab 不会困在面板内。B09 按框架的 `transition-fast` 播放进出场，`slide-from`
//! 让面板从贴边一侧滑入/滑出，reduced motion 直接呈现最终状态。
//!
//! 贴边方向来自 [`SheetSide`]：`Start`/`End` 是行内逻辑边，随环境方向翻转；
//! `Left`/`Right`/`Top`/`Bottom` 是物理边。面板尺寸受窗口客户区的 100% 上限
//! 约束，颜色、边框、圆角与阴影全部来自主题 token。
//!
//! 已知边界：非模态面板默认不渲染 dismiss 层，页面交互保留；显式打开
//! `outside_press_dismiss` 后，覆盖窗口的透明层会消费第一次外点按下，页面
//! 交互在面板打开期间被阻断。窗口框架的 UIA 边界因此是窗口客户区而不是
//! 面板矩形。面板内容超出固定尺寸时由面板自身的滚动容器接管。

mod controller;
mod mount;
mod options;

#[cfg(test)]
mod tests;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{Children, ElementRef, MountPlan, MountResult};
use zenui_view::child;

pub use controller::SheetController;
use mount::{SheetSpec, mount_sheet};
pub use options::{SheetChangeHandler, SheetCloseHandler, SheetOpen, SheetOptions, SheetSide};

/// `Drawer` 组件与其控制器的别名：同一份边缘面板实现，默认非模态。
pub type DrawerController = SheetController;

/// 窗口内模态边缘面板：背板、贴边面板、标题与可选描述。
///
/// `title` 是必需的可访问名称来源，空白标题在挂载期拒绝；`description`
/// 为空串时不渲染描述。`controller` 必须由模态选项构造（[`SheetOptions`]
/// 默认模态；[`SheetOptions::drawer`] 是非模态的 Drawer 默认值，用于
/// `Sheet` 会在挂载期被拒绝）。框架以 `labelled-by` 指向标题、`described-by`
/// 指向描述，UIA 名称与 HelpText 因此来自这两段已提交文本。
///
/// ```rust,ignore
/// let controller = SheetController::new(
///     SheetOptions::default().side(SheetSide::End),
/// )?;
/// view! {
///     <Sheet
///         title="Filters"
///         description="Changes apply to the current view."
///         controller={controller.clone()}
///     >
///         <view class="flex flex-col gap-2">
///             <text>"Panel content"</text>
///             <button label="Apply" on:click={move || controller.close_pressed()}>"Apply"</button>
///         </view>
///     </Sheet>
/// }
/// ```
///
/// 打开时初始焦点落在面板表面；Tab/Shift+Tab 在作用域内循环，关闭后焦点
/// 回到打开前的焦点身份。Escape 与背板按下默认关闭，可在 [`SheetOptions`]
/// 中关闭；受控打开的用户意图只产生提案。
#[component(root = ::zenui_runtime)]
pub fn Sheet(
    title: impl Into<String>,
    description: impl Into<String>,
    controller: SheetController,
    children: impl Into<Children>,
) -> MountResult<MountPlan> {
    let title = title.into();
    let description = description.into();
    if title.trim().is_empty() || !controller.is_modal() {
        return Err(zenui_runtime::MountError::Component("Sheet"));
    }
    let description = (!description.trim().is_empty()).then_some(description);
    let options = controller.options();
    mount_sheet(
        &controller,
        SheetSpec {
            title,
            description,
            side: options.side_value(),
            size: options.size_value(),
            modal: true,
            outside_dismiss: options.dismisses_on_outside_press(),
            trigger: None,
            body: vec![child(children.into())],
        },
    )
}

/// 贴边抽屉：默认非模态的边缘面板，也支持模态变体。
///
/// 用 [`SheetOptions::drawer`] 构造控制器得到非模态默认值：没有背板，
/// 页面在面板之外保持指针与键盘可交互，Tab 不会被困在面板内。`.modal(true)`
/// 让它与 `Sheet` 一样成为 B07 模态作用域，获得背板、焦点陷阱与焦点恢复。
///
/// `trigger` 是打开面板的那个控件的 [`ElementRef`]。给出它时，面板打开后
/// 焦点移到面板表面，Escape 或显式关闭后焦点回到 trigger；不给时面板是
/// 工具窗口，打开与关闭都不移动焦点。模态变体由 B07 作用域自己保存与恢复
/// 焦点，不读取 `trigger`。
///
/// Escape 只在焦点位于面板子树内时关闭；非模态面板没有全局键盘监听。
/// 外点关闭默认关闭；显式打开后渲染覆盖窗口的透明 dismiss 层，第一次外点
/// 按下被消费并关闭面板。受控打开的用户意图只产生提案。
///
/// ```rust,ignore
/// let controller = SheetController::new(
///     SheetOptions::drawer().side(SheetSide::Start).size(Length::em(20.0)),
/// )?;
/// let trigger = element_ref();
/// let open = controller.clone();
/// view! {
///     <view>
///         <button ref={trigger} label="Menu" on:click={move || open.open()}>"Menu"</button>
///         <Drawer
///             title="Navigation"
///             description="The page stays interactive beside the drawer."
///             controller={controller.clone()}
///             trigger={trigger}
///         >
///             <button label="Close" on:click={move || controller.close_pressed()}>"Close"</button>
///         </Drawer>
///     </view>
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn Drawer(
    title: impl Into<String>,
    description: impl Into<String>,
    controller: DrawerController,
    #[optional] trigger: Option<ElementRef>,
    children: impl Into<Children>,
) -> MountResult<MountPlan> {
    let title = title.into();
    let description = description.into();
    if title.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("Drawer"));
    }
    let description = (!description.trim().is_empty()).then_some(description);
    let options = controller.options();
    mount_sheet(
        &controller,
        SheetSpec {
            title,
            description,
            side: options.side_value(),
            size: options.size_value(),
            modal: options.is_modal(),
            outside_dismiss: options.dismisses_on_outside_press(),
            trigger,
            body: vec![child(children.into())],
        },
    )
}
