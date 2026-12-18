//! 对话框组件：窗口内模态 `Dialog` 与确认流 `AlertDialog`。
//!
//! 两个组件都是 C05 弹层栈的适配器：控制器拥有打开状态与唯一一次
//! `Close`，组件只渲染铺满窗口的框架、模态背板与居中面板。框架发布
//! `dialog`/`alertdialog` + `modal` 语义，B07 因此接管 Tab 循环、背景
//! inert、窗口级滚动阻止与关闭后的焦点恢复；B09 按框架自己的
//! `transition-fast` 播放进出场，并在 reduced motion 下跳过。组件不实现
//! 第二套焦点作用域，也不读取放置几何。
//!
//! 初始焦点属于 B07 的“作用域内第一个可聚焦元素”：`AlertDialog` 的面板
//! 容器不是焦点目标，动作用取消在前，因此打开时聚焦取消；`Dialog` 的面板
//! 根可程序化聚焦，打开时先落在对话框表面，Tab 再进入内容。
//!
//! 已知边界：窗口框架按窗口客户区布局，对话框的 UIA 边界因此是窗口客户区
//! 而不是面板矩形；面板宽度固定为 22em，超长内容由框架视口裁剪。阴影、
//! 背板颜色与圆角全部来自主题 token。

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
use zenui_runtime::{Children, MountPlan, MountResult};
use zenui_style::vocabulary::Role;
use zenui_view::child;

pub use controller::DialogController;
use mount::{DialogSpec, alert_actions, mount_dialog};
pub use options::{
    AlertDialogOptions, DialogActionHandler, DialogChangeHandler, DialogCloseHandler, DialogOpen,
    DialogOptions,
};

/// 窗口内模态对话框：模态背板、居中面板、标题与可选描述。
///
/// `title` 是必需的可访问名称来源，空白标题在挂载期拒绝；`description`
/// 为空串时不渲染描述。框架以 `labelled-by` 指向标题、`described-by` 指向
/// 描述，UIA 名称与 HelpText 因此来自这两段已提交文本。正文与动作由位置
/// children 提供。
///
/// ```rust,ignore
/// let controller = DialogController::new(DialogOptions::default())?;
/// view! {
///     <Dialog
///         title="Rename this file?"
///         description="The new name replaces the current one."
///         controller={controller.clone()}
///     >
///         <view class="flex flex-row justify-end gap-2">
///             <button label="Cancel" on:click={move || controller.close_pressed()}>"Cancel"</button>
///         </view>
///     </Dialog>
/// }
/// ```
///
/// 打开时的初始焦点落在对话框表面；Tab/Shift+Tab 在作用域内循环，关闭后
/// 焦点回到打开前的焦点身份。Escape 与背板按下默认关闭，可在
/// [`DialogOptions`] 中关闭；受控打开的用户意图只产生提案。
#[component(root = ::zenui_runtime)]
pub fn Dialog(
    title: impl Into<String>,
    description: impl Into<String>,
    controller: DialogController,
    children: impl Into<Children>,
) -> MountResult<MountPlan> {
    let title = title.into();
    let description = description.into();
    if title.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("Dialog"));
    }
    let description = (!description.trim().is_empty()).then_some(description);
    mount_dialog(
        &controller,
        DialogSpec {
            title,
            description,
            role: Role::Dialog,
            focusable_panel: true,
            outside_dismiss: true,
            body: vec![child(children.into())],
        },
    )
}

/// 确认/取消对话框：显式的两个动作、破坏性强调与取消优先的初始焦点。
///
/// 面板发布 `alertdialog` 角色；确认按钮只在激活时调用 `on_confirm`，随后
/// 与取消一样经控制器关闭（受控模式下只是提案）。Escape 默认等价于取消，
/// 不调用 `on_confirm`；背板按下不关闭，也不穿透——背景仍由模态作用域
/// 保持 inert。动作按取消、确认的顺序渲染，因此 B07 的初始焦点落在取消上。
///
/// ```rust,ignore
/// let controller = DialogController::new(DialogOptions::default())?;
/// view! {
///     <AlertDialog
///         title="Delete this file?"
///         message="This cannot be undone."
///         on_confirm={move || delete()}
///         controller={controller.clone()}
///         options={AlertDialogOptions::default().danger(true).confirm_label("Delete")}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn AlertDialog(
    title: impl Into<String>,
    message: impl Into<String>,
    on_confirm: DialogActionHandler,
    controller: DialogController,
    options: AlertDialogOptions,
) -> MountResult<MountPlan> {
    let title = title.into();
    let message = message.into();
    if title.trim().is_empty()
        || message.trim().is_empty()
        || options.confirm_label_value().trim().is_empty()
        || options.cancel_label_value().trim().is_empty()
    {
        return Err(zenui_runtime::MountError::Component("AlertDialog"));
    }
    let actions = alert_actions(&controller, on_confirm, &options);
    mount_dialog(
        &controller,
        DialogSpec {
            title,
            description: Some(message),
            role: Role::AlertDialog,
            focusable_panel: false,
            outside_dismiss: false,
            body: vec![actions],
        },
    )
}
