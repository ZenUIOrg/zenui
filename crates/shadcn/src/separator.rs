//! `Separator` 皮肤部件：发布 slot 与方向，把编译期配方表交给调用方渲染的元素。

use zenui_macro::{component, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_view::{ClassInput, PartContext, PartRenderer, attr};

use crate::recipe::{SeparatorOrientation, separator_recipe};

/// shadcn `Separator` 的皮肤部件。
///
/// 发布 `data-slot="separator"`、`data-orientation` 与编译期配方表（`Origin::Components`）；
/// 默认直接渲染 `<view part={part} />`，也可通过 `render={|part| ...}` 交给调用方自定义元素。
#[component(root = ::zenui_runtime)]
pub fn Separator(
    #[optional] orientation: SeparatorOrientation,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let part = PartContext::new()
        .attr(attr("data-slot", "separator"))
        .attr(attr("data-orientation", orientation.as_str()))
        .sheet(separator_recipe(orientation))
        .class_input(class);
    if let Some(render) = render {
        return render.render(part);
    }
    view! { <view part={part} /> }
}
