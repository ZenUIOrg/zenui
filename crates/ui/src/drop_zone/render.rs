//! `DropZone` 的挂载计划：虚线感边框区域、说明与状态文本。
//!
//! 根节点是唯一参与命中的元素：文本子节点全部 `hit-transparent`，因此
//! 指针与 OLE 拖放悬停都落在根上，`hover:` 与 `drag-over:` 条件只按根
//! 解析。拖放悬停是宿主的 `SceneEnv` 瞬态，组件不保存第二份悬停状态。

use zenui_runtime::{MountPlan, MountResult, Read, element_ref};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{PlanNode, keyed_attr, semantic_label, semantic_relation, semantic_role, show};

use super::controller::DropZoneController;

#[inline]
pub(crate) fn root_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!(
        "flex flex-col items-center justify-center gap-1 p-6 bg-surface text-foreground border border-border rounded-md hover:bg-muted data-drag-over:border-primary data-drag-over:bg-muted"
    )
}
#[inline]
fn label_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!("text-sm font-semibold")
}
#[inline]
fn description_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!("text-sm text-muted-foreground")
}
#[inline]
fn status_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!("text-xs text-muted-foreground")
}

/// 构造拖放区域的完整挂载计划。
pub(crate) fn root(
    controller: &DropZoneController,
    label: String,
    description: String,
) -> MountResult<PlanNode> {
    let description_ref = element_ref();
    let hit_transparent = || {
        keyed_attr(
            "hit-transparent",
            AttrKey::HitTransparent,
            Read::<bool>::Static(true),
        )
    };
    let mut children = Vec::with_capacity(3);
    children.push(crate::ui_element(
        "text",
        vec![hit_transparent()],
        label_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(label.clone()))],
    ));
    if !description.trim().is_empty() {
        children.push(crate::ui_element_with_ref(
            "text",
            description_ref,
            vec![hit_transparent()],
            description_styles(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(description))],
        ));
    }
    children.push(show(
        controller.visible_read(),
        {
            let message = controller.message_read();
            move || {
                Ok(MountPlan::new(vec![crate::ui_element(
                    "text",
                    vec![semantic_role(Role::Status), hit_transparent()],
                    status_styles(),
                    Vec::new(),
                    vec![PlanNode::Text(message.clone())],
                )]))
            }
        },
        None,
    ));
    let attrs = vec![
        semantic_role(Role::Group),
        semantic_label(Read::Static(label)),
        semantic_relation(AttrKey::DescribedBy, description_ref),
        keyed_attr("disabled", AttrKey::Disabled, controller.disabled_read()),
    ];
    Ok(crate::ui_element(
        "view",
        attrs,
        root_styles(),
        Vec::new(),
        children,
    ))
}
