//! `DropZone` 的挂载计划：虚线感边框区域、说明与状态文本。
//!
//! 根节点是唯一参与命中的元素：文本子节点全部 `hit-transparent`，因此
//! 指针与 OLE 拖放悬停都落在根上，`hover:` 与 `drag-over:` 条件只按根
//! 解析。拖放悬停是宿主的 `SceneEnv` 瞬态，组件不保存第二份悬停状态。

use std::sync::LazyLock;

use zenui_runtime::{MountPlan, MountResult, Read, element_ref};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{
    PlanNode, keyed_attr, semantic_label, semantic_relation, semantic_role, show, styled_element,
    styled_element_with_ref,
};

use super::controller::DropZoneController;

const ROOT_CLASSES: &str = "flex flex-col items-center justify-center gap-1 p-6 bg-surface text-default border border-default rounded-md hover:bg-control drag-over:border-accent drag-over:bg-control";
const LABEL_CLASSES: &str = "text-sm font-semibold";
const DESCRIPTION_CLASSES: &str = "text-sm text-muted";
const STATUS_CLASSES: &str = "text-xs text-muted";

static ROOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROOT_CLASSES));
static LABEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(LABEL_CLASSES));
static DESCRIPTION_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(DESCRIPTION_CLASSES));
static STATUS_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(STATUS_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal drop zone class literal {classes:?}: {errors:?}")
    })
}

/// 根节点的 class 声明；内部测试用它断言悬停与拖放悬停样式。
#[cfg(test)]
pub(crate) fn root_styles() -> &'static [StyleDeclaration] {
    ROOT_STYLES.as_slice()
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
    children.push(styled_element(
        "text",
        vec![hit_transparent()],
        LABEL_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(label.clone()))],
    ));
    if !description.trim().is_empty() {
        children.push(styled_element_with_ref(
            "text",
            description_ref,
            vec![hit_transparent()],
            DESCRIPTION_STYLES.as_slice(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(description))],
        ));
    }
    children.push(show(
        controller.visible_read(),
        {
            let message = controller.message_read();
            move || {
                Ok(MountPlan::new(vec![styled_element(
                    "text",
                    vec![semantic_role(Role::Status), hit_transparent()],
                    STATUS_STYLES.as_slice(),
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
    Ok(styled_element(
        "view",
        attrs,
        ROOT_STYLES.as_slice(),
        Vec::new(),
        children,
    ))
}
