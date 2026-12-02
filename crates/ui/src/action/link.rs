//! `Link`：可访问的文本导航动作。

use std::rc::Rc;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use super::{
    ActivateHandler, LinkOptions, focusable_attrs, link_color, link_role, link_styles,
    link_text_style, mount_action, named, require_access_key, require_label,
};

/// 文本导航动作。
///
/// 链接是带 `link` 角色的 `text` 元素：可聚焦、可被 Tab 到达，但不会建立
/// 焦点作用域或困住焦点。Enter/Space 与 Alt 助记符都经可按下行为激活一次
/// `on_click`；指针激活沿用运行时 click 路由，按下聚焦、抬起在目标外则
/// 不激活。
///
/// 颜色只引用主题 token：默认主强调色、已访问次要文字色、禁用文字色。
/// 禁用链接离开焦点顺序并拒绝激活；UIA 暴露 Hyperlink 控制类型与 Invoke
/// 模式，名称来自 `label`。
#[component(root = ::zenui_runtime)]
pub fn Link(
    label: impl Into<String>,
    on_click: ActivateHandler,
    options: LinkOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "Link")?;
    require_access_key(options.access_key, "Link")?;
    let color = link_color(&options.disabled, &options.visited);
    let mut attrs = focusable_attrs();
    attrs.push(named(&label));
    attrs.push(link_role());
    let activate = Rc::new(move || on_click.call());
    mount_action(
        options.base(),
        activate,
        "text",
        link_styles(),
        vec![link_text_style(color)],
        attrs,
        vec![zenui_view::PlanNode::Text(zenui_view::Read::Static(label))],
    )
}
