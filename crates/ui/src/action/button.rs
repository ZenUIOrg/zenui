//! `Button` 与 `IconButton`：可按下行为的动作按钮。

use std::rc::Rc;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use super::{
    ActivateHandler, ButtonOptions, IconButtonOptions, button_children, button_styles,
    icon_button_styles, icon_only_children, mount_action, named, require_access_key, require_icon,
    require_label,
};

/// 文本动作按钮，带可选的装饰图标。
///
/// 变体与尺寸来自 [`ButtonOptions`] 的 token 化静态样式；`loading` 复用
/// 禁用语义，禁用与加载期间指针、键盘、助记符与 UIA 激活都被拒绝，因此
/// 一次交互最多触发一次 `on_click`。Enter/Space 由可按下行为消费并激活，
/// 运行时原生按钮默认不会补发第二次 click。
///
/// 可访问名称来自 `label`；指针按下聚焦，焦点环使用 `focus-visible` 主题
/// token。UIA 暴露 Button 控制类型与 Invoke 模式，`access-key` 映射为
/// AccessKey。
#[component(root = ::zenui_runtime)]
pub fn Button(
    label: impl Into<String>,
    on_click: ActivateHandler,
    options: ButtonOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "Button")?;
    if let Some(icon) = options.icon {
        require_icon(icon, "Button")?;
    }
    require_access_key(options.access_key, "Button")?;
    let children = button_children(label.clone(), options.icon, options.icon_position);
    let activate = Rc::new(move || on_click.call());
    mount_action(
        options.base(),
        activate,
        "button",
        button_styles(options.variant, options.size),
        Vec::new(),
        vec![named(&label)],
        children,
    )
}

/// 只有图标的动作按钮；`label` 是必需的辅助技术名称。
///
/// 交互、禁用、加载与助记符语义与 [`Button`] 相同。图标是装饰叶节点，
/// 不进入辅助功能树；方向性箭头按 RTL 显式镜像。
#[component(root = ::zenui_runtime)]
pub fn IconButton(
    label: impl Into<String>,
    icon: &'static str,
    on_click: ActivateHandler,
    options: IconButtonOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "IconButton")?;
    require_icon(icon, "IconButton")?;
    require_access_key(options.access_key, "IconButton")?;
    let activate = Rc::new(move || on_click.call());
    mount_action(
        options.base(),
        activate,
        "button",
        icon_button_styles(options.variant, options.size),
        Vec::new(),
        vec![named(&label)],
        icon_only_children(icon),
    )
}
