//! `VisuallyHidden`：只进入辅助功能树的文本。
//!
//! 内容被裁到 1×1 逻辑点的绝对定位盒子里并完全透明，因此不占页面流、
//! 不参与可见排版，也不会被误认为可交互内容；场景仍为文本生成节点，
//! 读屏与 UIA 客户端能读到它。组件只接受文本，不包裹任意子树：隐藏的
//! 可聚焦控件会制造没有视觉反馈的 Tab stop，这类组合不在本组件的契约内。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read};
use zenui_style::{Opacity, StyleDeclaration, parse_class_literal};
use zenui_view::{PlanNode, style_opacity, styled_element};

/// 仅供辅助技术的文本。
///
/// `text` 是读屏与 UIA 的名称来源；空或纯空白文本在挂载期拒绝，因为隐藏
/// 的空节点只是噪声。组件没有焦点、动作或角色覆盖：文本节点保持 intrinsic
/// 的 Text 控制类型，永远不在 Tab 顺序中。
#[component(root = ::zenui_runtime)]
pub fn VisuallyHidden(text: impl Into<Read<String>>) -> MountResult<MountPlan> {
    let text = text.into();
    if text
        .clone()
        .read_once()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err(MountError::Component("VisuallyHidden"));
    }
    Ok(MountPlan::new(vec![styled_element(
        "view",
        Vec::new(),
        CONTAINER_STYLES.as_slice(),
        vec![style_opacity(Read::Static(Opacity::percent(0)))],
        vec![styled_element(
            "text",
            Vec::new(),
            TEXT_STYLES.as_slice(),
            Vec::new(),
            vec![PlanNode::Text(text)],
        )],
    )]))
}

const CONTAINER_CLASSES: &str = "absolute w-1 h-1 overflow-hidden";
const TEXT_CLASSES: &str = "text-sm";

static CONTAINER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parse_class_literal(CONTAINER_CLASSES).unwrap_or_else(|errors| {
        panic!("invalid internal VisuallyHidden class literal: {errors:?}")
    })
});
static TEXT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| {
    parse_class_literal(TEXT_CLASSES).unwrap_or_else(|errors| {
        panic!("invalid internal VisuallyHidden class literal: {errors:?}")
    })
});
