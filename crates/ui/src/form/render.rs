//! `Form` 的挂载计划：表单容器、错误摘要与动作行。
//!
//! 根节点是运行时 `form` intrinsic：单行输入的 Enter、`type="submit"` 按钮
//! 与辅助技术提交都走运行时唯一的表单提交路径。组件不叠加第二条 Enter
//! 处理；多行输入自己消费 Enter 插入换行，因此不会提交。
//!
//! 错误摘要只在最近一次提交被拒绝后显示，角色是 `status`（礼貌播报），
//! 与字段自身的 `alert` 错误区域分开。动作按钮复用可按下行为；加载与禁用
//! 只门禁动作，禁用同时经继承语义影响子字段。

use std::sync::LazyLock;

use zenui_runtime::{MountPlan, MountResult, Read, SubmitEvent, element_ref};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, StyleDeclaration, parse_class_literal, token::ColorToken};
use zenui_view::{
    Children, PlanNode, attr, keyed_attr, on_submit, semantic_label, semantic_role, semantic_state,
    show, style_color, styled_element,
};

use super::controller::FormController;
use crate::action::{ActivateHandler, ButtonOptions, ButtonVariant, button_node};

const ROOT_CLASSES: &str = "flex flex-col gap-3";
const SUMMARY_CLASSES: &str = "text-sm";
const ACTIONS_CLASSES: &str = "flex flex-row gap-2 items-center";

static ROOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROOT_CLASSES));
static SUMMARY_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(SUMMARY_CLASSES));
static ACTIONS_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ACTIONS_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal form class literal {classes:?}: {errors:?}")
    })
}

/// 构造表单的完整挂载计划。
pub(crate) fn root(
    controller: &FormController,
    label: String,
    children: Children,
) -> MountResult<PlanNode> {
    let options = controller.options();
    let submit_label = options.submit_text().to_owned();
    let reset_label = options.reset_text().map(str::to_owned);
    let cancel_label = options.cancel_text().map(str::to_owned);
    let rejected = controller.rejected_read();
    let summary = controller.summary_read();
    // 摘要只在拒绝后可见；文本本身随提交/拒绝/重置/取消更新，字段编辑不
    // 重算摘要，字段自己的错误区域仍然实时。
    let summary_node = show(
        rejected.clone(),
        move || {
            Ok(MountPlan::new(vec![styled_element(
                "text",
                vec![semantic_role(Role::Status)],
                SUMMARY_STYLES.as_slice(),
                vec![style_color(Read::Static(Color::Token(
                    ColorToken::Destructive,
                )))],
                vec![PlanNode::Text(summary.clone())],
            )]))
        },
        None,
    );
    let actions = actions_row(controller, submit_label, reset_label, cancel_label)?;
    let submit = {
        let controller = controller.clone();
        move |event: &mut SubmitEvent| controller.submit_from_event(event)
    };
    let attrs = vec![
        semantic_role(Role::Group),
        semantic_label(Read::Static(label)),
        keyed_attr("disabled", AttrKey::Disabled, controller.disabled_read()),
        semantic_state(AttrKey::Invalid, rejected),
        on_submit(submit),
    ];
    Ok(styled_element(
        "form",
        attrs,
        ROOT_STYLES.as_slice(),
        Vec::new(),
        vec![summary_node, PlanNode::Children(children), actions],
    ))
}

fn actions_row(
    controller: &FormController,
    submit_label: String,
    reset_label: Option<String>,
    cancel_label: Option<String>,
) -> MountResult<PlanNode> {
    let blocked = controller.blocked_memo();
    let disabled = controller.disabled_memo();
    let submit = button_node(
        element_ref(),
        submit_label,
        ActivateHandler::new(|| {
            // 提交由运行时 `type="submit"` 默认动作派发到最近 form；这里
            // 只保留可按下行为的一次激活，不合成第二条提交路径。
        }),
        ButtonOptions::new()
            .variant(ButtonVariant::Primary)
            .disabled(blocked),
        vec![attr("type", "submit")],
        None,
    )?;
    let mut children = Vec::with_capacity(3);
    children.push(submit);
    if let Some(label) = reset_label {
        let reset = {
            let controller = controller.clone();
            move || controller.reset()
        };
        children.push(button_node(
            element_ref(),
            label,
            ActivateHandler::new(reset),
            ButtonOptions::new()
                .variant(ButtonVariant::Secondary)
                .disabled(blocked),
            Vec::new(),
            None,
        )?);
    }
    if let Some(label) = cancel_label {
        let cancel = {
            let controller = controller.clone();
            move || controller.cancel()
        };
        children.push(button_node(
            element_ref(),
            label,
            ActivateHandler::new(cancel),
            ButtonOptions::new()
                .variant(ButtonVariant::Ghost)
                .disabled(disabled),
            Vec::new(),
            None,
        )?);
    }
    Ok(styled_element(
        "view",
        Vec::new(),
        ACTIONS_STYLES.as_slice(),
        Vec::new(),
        children,
    ))
}
