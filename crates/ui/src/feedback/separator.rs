//! 无样式 `Separator` 原语（对齐 `@ui-sdk/core/separator`）：只发布方向数据属性与
//! 语义/装饰角色，不携带任何视觉样式。

use zenui_macro::{component, view};
use zenui_runtime::Read;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{PartContext, PartRenderer, attr, semantic_role, semantic_state, semantic_text};

/// 分隔线的方向（镜像 `@ui-sdk/core/separator` 的 `orientation`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SeparatorOrientation {
    /// 水平分隔线（默认）。
    #[default]
    Horizontal,
    /// 垂直分隔线。
    Vertical,
}

impl SeparatorOrientation {
    /// 全部 2 种方向（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 2] = [Self::Horizontal, Self::Vertical];

    /// 写入 `data-orientation` 与 `aria-orientation` 的规范文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

/// 无样式 `Separator` 原语。
///
/// - 默认（`decorative = false`）发布 `role="separator"`、`aria-orientation` 与
///   `data-orientation`；UIA 映射为带方向的 `ControlType::Separator`。
/// - `decorative = true` 时发布 `role="spacer"` 与 `aria-hidden="true"`，整树跳过而不暴露
///   给辅助技术，同时仍保留 `data-orientation` 供皮肤层（如 `zenui::shadcn::Separator`）排版。
/// - 支持多态 `render` 与 `view!` 属性透传；不附带任何视觉样式。
#[component(root = ::zenui_runtime)]
pub fn Separator(
    #[optional] orientation: SeparatorOrientation,
    #[optional] decorative: bool,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let orientation_str = orientation.as_str();
    let mut part = PartContext::new().attr(attr("data-orientation", orientation_str));
    if decorative {
        part = part
            .attr(semantic_role(Role::Spacer))
            .attr(semantic_state(AttrKey::AriaHidden, Read::Static(true)));
    } else {
        part = part
            .attr(semantic_role(Role::Separator))
            .attr(semantic_text(
                AttrKey::Orientation,
                Read::Static(orientation_str.to_owned()),
            ));
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}
