//! `FilePicker` 的挂载计划：原生触发按钮与状态区。
//!
//! 触发器直接挂载原生 `<button type="button">`：指针、Enter/Space、禁用门与
//! UIA Invoke 全部由 `zenui-runtime` 单路径处理。状态区是 `status` 角色文本，
//! 打开中、取消、所选路径与失败原因随状态 signal 更新，辅助技术按实时区域差异播报。

use zenui_runtime::{MountPlan, MountResult, Read};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{ClickEvent, PlanNode, keyed_attr, on_click, semantic_label, semantic_role, show};

use super::controller::FilePickerController;
use crate::action::require_label;

static ROOT_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-col gap-2"));
static TRIGGER_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "px-3 py-2 text-base gap-2 rounded-sm bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 disabled:opacity-50 disabled:text-disabled-foreground"
        )
    });
static STATUS_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-sm text-muted-foreground"));

/// 构造文件选择器的完整挂载计划。
pub(crate) fn root(controller: &FilePickerController, label: String) -> MountResult<PlanNode> {
    require_label(&label, "FilePicker")?;
    let trigger = {
        let open_controller = controller.clone();
        crate::ui_element(
            "button",
            vec![
                keyed_attr("type", AttrKey::Type, "button"),
                semantic_label(Read::Static(label.clone())),
                keyed_attr(
                    "disabled",
                    AttrKey::Disabled,
                    Read::from(controller.blocked_memo()),
                ),
                on_click(move |_event: &mut ClickEvent| open_controller.open()),
            ],
            *TRIGGER_STYLES,
            Vec::new(),
            vec![PlanNode::Text(Read::Static(label))],
        )
    };
    let status = show(
        controller.visible_read(),
        {
            let message = controller.message_read();
            move || {
                Ok(MountPlan::new(vec![crate::ui_element(
                    "text",
                    vec![semantic_role(Role::Status)],
                    *STATUS_STYLES,
                    Vec::new(),
                    vec![PlanNode::Text(message.clone())],
                )]))
            }
        },
        None,
    );
    Ok(crate::ui_element(
        "view",
        Vec::new(),
        *ROOT_STYLES,
        Vec::new(),
        vec![trigger, status],
    ))
}
