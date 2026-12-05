//! `Separator` 皮肤部件：发布 slot 与方向，把配方交给调用方渲染的元素。

use zenui_macro::component;
use zenui_style::vocabulary::DataKey;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_view::{MountPlan, MountResult};
use zenui_view::{PartContext, PartRenderer, data_attr};

use crate::recipe::{SeparatorOrientation, separator_recipe};

/// shadcn `Separator` 的皮肤部件。
///
/// 部件不拥有元素：它发布 `data-slot="separator"`、`data-orientation` 与
/// 配方 class，调用方渲染自己的元素并用 [`PartContext::apply_to`] 合并。
/// 配方 class 在前、调用方 class 在后，同属性同条件按后来者胜。
///
/// 语义模式与装饰模式属于 `zenui-ui` 的原语，本部件不发布角色或方向语义。
#[component(root = ::zenui_view)]
pub fn Separator(
    #[optional] orientation: SeparatorOrientation,
    render: PartRenderer,
) -> MountResult<MountPlan> {
    let part = PartContext::new()
        .attr(data_attr(DataKey::Slot, "separator"))
        .attr(data_attr(DataKey::Orientation, orientation.as_str()))
        .class(separator_recipe(orientation));
    render.render(part)
}
