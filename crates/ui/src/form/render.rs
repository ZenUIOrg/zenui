//! `Form` 的挂载计划：表单容器、错误摘要与动作行。
//!
//! 根节点是运行时 `form` intrinsic：单行输入的 Enter、`type="submit"` 按钮
//! 与辅助技术提交都走运行时唯一的表单提交路径。组件不叠加第二条 Enter
//! 处理；多行输入自己消费 Enter 插入换行，因此不会提交。
//!
//! 错误摘要只在最近一次提交被拒绝后显示，角色是 `status`（礼貌播报），
//! 与字段自身的 `alert` 错误区域分开。动作按钮直接使用原生 `<button>`；加载与禁用
//! 只门禁动作，禁用同时经继承语义影响子字段。

use zenui_runtime::{MountPlan, MountResult, Read, SubmitEvent};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, token::ColorToken};
use zenui_view::{
    Children, ClickEvent, PlanNode, keyed_attr, on_click, on_submit, semantic_label, semantic_role,
    semantic_state, show,
};

use super::controller::FormController;
use crate::action::require_label;

static ROOT_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-col gap-3"));
static SUMMARY_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("text-sm"));
static ACTIONS_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-row gap-2 items-center"));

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
            Ok(MountPlan::new(vec![crate::ui_element(
                "text",
                vec![semantic_role(Role::Status)],
                *SUMMARY_STYLES,
                vec![zenui_view::style_css(
                    "color",
                    Read::Static(Color::Token(ColorToken::Destructive)),
                )],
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
    Ok(crate::ui_element(
        "form",
        attrs,
        *ROOT_STYLES,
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
    require_label(&submit_label, "Form")?;
    let blocked = controller.blocked_memo();
    let disabled = controller.disabled_memo();
    let submit = crate::ui_element(
        "button",
        vec![
            keyed_attr("type", AttrKey::Type, "submit"),
            semantic_label(Read::Static(submit_label.clone())),
            keyed_attr("disabled", AttrKey::Disabled, Read::from(blocked)),
        ],
        *SUBMIT_BUTTON_STYLES,
        Vec::new(),
        vec![PlanNode::Text(Read::Static(submit_label))],
    );
    let mut children = Vec::with_capacity(3);
    children.push(submit);
    if let Some(label) = reset_label {
        require_label(&label, "Form")?;
        let reset_controller = controller.clone();
        children.push(crate::ui_element(
            "button",
            vec![
                keyed_attr("type", AttrKey::Type, "button"),
                semantic_label(Read::Static(label.clone())),
                keyed_attr("disabled", AttrKey::Disabled, Read::from(blocked)),
                on_click(move |_event: &mut ClickEvent| reset_controller.reset()),
            ],
            *SECONDARY_BUTTON_STYLES,
            Vec::new(),
            vec![PlanNode::Text(Read::Static(label))],
        ));
    }
    if let Some(label) = cancel_label {
        require_label(&label, "Form")?;
        let cancel_controller = controller.clone();
        children.push(crate::ui_element(
            "button",
            vec![
                keyed_attr("type", AttrKey::Type, "button"),
                semantic_label(Read::Static(label.clone())),
                keyed_attr("disabled", AttrKey::Disabled, Read::from(disabled)),
                on_click(move |_event: &mut ClickEvent| cancel_controller.cancel()),
            ],
            *GHOST_BUTTON_STYLES,
            Vec::new(),
            vec![PlanNode::Text(Read::Static(label))],
        ));
    }
    Ok(crate::ui_element(
        "view",
        Vec::new(),
        *ACTIONS_STYLES,
        Vec::new(),
        children,
    ))
}

static SUBMIT_BUTTON_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "px-3 py-2 text-base gap-2 rounded-sm bg-primary text-primary-foreground border-0 hover:bg-primary-hover active:bg-primary-pressed focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 disabled:opacity-50 disabled:text-disabled-foreground"
        )
    });
static SECONDARY_BUTTON_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "px-3 py-2 text-base gap-2 rounded-sm bg-muted text-foreground hover:bg-muted-hover active:bg-muted-pressed focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 disabled:opacity-50 disabled:text-disabled-foreground"
        )
    });
static GHOST_BUTTON_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "px-3 py-2 text-base gap-2 rounded-sm bg-surface text-foreground border-0 hover:bg-muted active:bg-muted-pressed focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 disabled:opacity-50 disabled:text-disabled-foreground"
        )
    });
