//! `Separator` 皮肤部件与 nova 配方：发布 `data-slot="separator"` 与方向数据属性，
//! 把编译期配方表（`Origin::Components`）交给默认 `<view>` 或调用方 `render` 元素。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_view::{ClassInput, PartContext, PartRenderer, attr};

/// 分隔线的方向；镜像 shadcn `Separator` 的 `orientation`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SeparatorOrientation {
    /// 水平线，占满包含块宽度；默认。
    #[default]
    Horizontal,
    /// 垂直线，在行内拉伸到交叉轴高度。
    Vertical,
}

impl SeparatorOrientation {
    /// 写入 `data-orientation` 的文本；class 的数据属性条件按同一文本匹配。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

/// `Separator` 的编译期 nova 配方表（直接落入 `Origin::Components`）。
#[must_use]
pub fn separator_recipe(orientation: SeparatorOrientation) -> &'static Sheet {
    match orientation {
        SeparatorOrientation::Horizontal => recipe!(
            root = ::zenui_runtime;
            "bg-border shrink-0 data-[orientation=horizontal]:h-px data-[orientation=horizontal]:w-full"
        ),
        SeparatorOrientation::Vertical => recipe!(
            root = ::zenui_runtime;
            "bg-border shrink-0 data-[orientation=vertical]:h-full data-[orientation=vertical]:w-px data-[orientation=vertical]:self-stretch"
        ),
    }
}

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
    view! { root = ::zenui_runtime; <view part={part} /> }
}

#[cfg(test)]
mod tests {
    use super::{SeparatorOrientation, separator_recipe};

    #[test]
    fn separator_recipes_compile_into_valid_cascade_sheets() {
        for orientation in [
            SeparatorOrientation::Horizontal,
            SeparatorOrientation::Vertical,
        ] {
            let sheet = separator_recipe(orientation);
            assert!(
                sheet.is_compiled(),
                "{orientation:?} recipe must be compiled"
            );
        }
        assert_eq!(SeparatorOrientation::Horizontal.as_str(), "horizontal");
        assert_eq!(SeparatorOrientation::Vertical.as_str(), "vertical");
    }
}
