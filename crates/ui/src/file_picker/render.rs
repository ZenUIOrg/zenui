//! `FilePicker` 的挂载计划：触发按钮与状态区。
//!
//! 触发器复用可按下行为：指针、键盘、助记符与辅助技术激活都经同一条
//! 路径调用控制器。状态区是 `status` 角色文本，打开中、取消、所选路径与
//! 失败原因随状态 signal 更新，辅助技术按实时区域差异播报。

use std::sync::LazyLock;

use zenui_runtime::{MountPlan, MountResult, element_ref};
use zenui_style::vocabulary::Role;
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{PlanNode, semantic_role, show, styled_element};

use super::controller::FilePickerController;
use crate::action::{ActivateHandler, ButtonOptions, ButtonVariant, button_node};

const ROOT_CLASSES: &str = "flex flex-col gap-2";
const STATUS_CLASSES: &str = "text-sm text-muted";

static ROOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROOT_CLASSES));
static STATUS_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(STATUS_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal file picker class literal {classes:?}: {errors:?}")
    })
}

/// 构造文件选择器的完整挂载计划。
pub(crate) fn root(controller: &FilePickerController, label: String) -> MountResult<PlanNode> {
    let trigger = {
        let open_controller = controller.clone();
        let activate = ActivateHandler::new(move || open_controller.open());
        button_node(
            element_ref(),
            label,
            activate,
            ButtonOptions::new()
                .variant(ButtonVariant::Secondary)
                .disabled(controller.blocked_memo()),
            Vec::new(),
            None,
        )?
    };
    let status = show(
        controller.visible_read(),
        {
            let message = controller.message_read();
            move || {
                Ok(MountPlan::new(vec![styled_element(
                    "text",
                    vec![semantic_role(Role::Status)],
                    STATUS_STYLES.as_slice(),
                    Vec::new(),
                    vec![PlanNode::Text(message.clone())],
                )]))
            }
        },
        None,
    );
    Ok(styled_element(
        "view",
        Vec::new(),
        ROOT_STYLES.as_slice(),
        Vec::new(),
        vec![trigger, status],
    ))
}
