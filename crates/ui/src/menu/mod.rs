//! 窗口内菜单与下拉菜单组件。
//!
//! [`Menu`] 是一块挂在已打开 overlay 里的菜单面板；[`DropdownMenu`] 组合
//! 一个按钮式 trigger、锚定在它下方的根 overlay 与同一份菜单面板。两者共享
//! 菜单行为的每层 roving 导航、子菜单路径、typeahead、复选/单选组与
//! Escape 逐层关闭；根 overlay 的 dismiss 顺序与关闭还焦点由弹层栈拥有。
//!
//! 项的稳定键是业务身份：`on_select`、受控勾选值与 [`MenuHandle`] 查询都用
//! 它。禁用项不参与导航、typeahead、悬停与激活；复选项翻转自身，单选项在
//! 同层同组内互斥。子菜单是其菜单项元素的逻辑子级 overlay，RTL 下沿行首
//! 方向展开。
//!
//! 根菜单之外的指针按下与焦点移动只有拥有已提交场景的适配器知道，因此
//! `DropdownMenu` 通过 [`MenuHandle`] 暴露 `outside_press`、`focus_left`、
//! `anchor_visibility`、`window_hidden` 与 `window_closed`：由页面或宿主
//! 把已提交命中与焦点映射成这些事件，弹层栈据此决定关闭顺序。

mod controller;
mod entry;
mod options;
mod render;

#[cfg(test)]
mod tests;

pub use controller::MenuHandle;
pub use entry::{MenuCheckboxItem, MenuEntry, MenuGroup, MenuItem, MenuRadioItem, MenuSubmenu};
pub use options::{
    DropdownMenuOptions, MenuActivate, MenuChecked, MenuCheckedChange, MenuDismiss, MenuOpen,
    MenuOpenChange, MenuOptions, MenuSelection,
};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};

/// 一块菜单面板。
///
/// 面板挂载即打开：它供已经由外层 overlay/上下文菜单打开的场景嵌入，自身
/// 不管理根 overlay。Escape 在有子菜单时逐层关闭，根层调用
/// [`MenuOptions::on_dismiss`] 交给所有者；激活后不关闭面板。
///
/// ```rust,ignore
/// view! {
///     <Menu
///         items={vec![
///             MenuEntry::Action(MenuItem::new("new", "New")),
///             MenuEntry::Separator,
///             MenuEntry::Checkbox(MenuCheckboxItem::new("wrap", "Word wrap", false)),
///         ]}
///         on_select={move |selection: MenuSelection| opened(selection.key())}
///         options={MenuOptions::new().label("Actions")}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn Menu(
    items: Vec<MenuEntry>,
    on_select: impl Into<MenuActivate>,
    options: MenuOptions,
) -> MountResult<MountPlan> {
    let inner = controller::mount_menu(&items, on_select.into(), &options, &MenuHandle::new())?;
    Ok(MountPlan::new(vec![render::root_panel(&inner)]))
}

/// 一个由按钮 trigger 打开的下拉菜单。
///
/// trigger 发布 `expanded` 状态（UIA ExpandCollapse）与到菜单面板的
/// `controls` 关系；Enter、Space、Down 与 Up 在关闭时打开菜单并聚焦首/末
/// 项，指针点击切换打开值。根 overlay 由弹层栈管理 dismiss 原因与还焦点；
/// 受控打开值以父级 signal 为准，用户与系统请求先经
/// [`DropdownMenuOptions::on_open_change`] 通知，父级同步写入时在同一手势内
/// 收敛。
///
/// ```rust,ignore
/// view! {
///     <DropdownMenu
///         trigger="Actions"
///         items={vec![
///             MenuEntry::Action(MenuItem::new("new", "New").shortcut("Ctrl+N")),
///             MenuEntry::Submenu(MenuSubmenu::new("format", "Format", vec![
///                 MenuEntry::Checkbox(MenuCheckboxItem::new("bold", "Bold", false)),
///             ])),
///         ]}
///         on_select={move |selection: MenuSelection| opened(selection.key())}
///         options={DropdownMenuOptions::new().label("Actions")}
///         handle={handle}
///     />
/// }
/// ```
#[component(root = ::zenui_runtime)]
pub fn DropdownMenu(
    trigger: impl Into<Read<String>>,
    items: Vec<MenuEntry>,
    on_select: impl Into<MenuActivate>,
    options: DropdownMenuOptions,
    handle: MenuHandle,
) -> MountResult<MountPlan> {
    let inner = controller::mount_dropdown(&items, on_select.into(), &options, &handle)?;
    Ok(MountPlan::new(vec![render::dropdown(
        &inner,
        trigger.into(),
        &options,
    )]))
}
