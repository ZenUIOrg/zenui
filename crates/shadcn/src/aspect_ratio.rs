//! shadcn `--base ui-sdk`（nova 风格）的 `AspectRatio` 比例容器与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/aspect-ratio.tsx`：
//! - 发布 `data-slot="aspect-ratio"`，经内联自定义属性 `--ratio` 与 `aspect-(--ratio)` 保持固定宽高比；
//! - 默认比例为 `1.0`（正方形），非有限或 `<= 0.0` 的非法比例在挂载期返回
//!   `MountError::Component("AspectRatio")` 拒绝；
//! - 支持 `class`（`Origin::Utilities` 覆写）、多态 `render` 与 `view!` 属性透传。

use zenui_macro::{component, recipe, view};
use zenui_runtime::MountError;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// `AspectRatio` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn aspect_ratio_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "relative aspect-(--ratio)"
    )
}

/// shadcn nova 皮肤的 `AspectRatio` 比例容器部件。
#[component(root = ::zenui_runtime)]
pub fn AspectRatio(
    #[optional] ratio: Option<f64>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ratio = ratio.unwrap_or(1.0);
    if !ratio.is_finite() || ratio <= 0.0 {
        return Err(MountError::Component("AspectRatio"));
    }
    let mut part = PartContext::new()
        .attr(attr("data-slot", "aspect-ratio"))
        .css_style("--ratio", format!("{ratio}"))
        .sheet(aspect_ratio_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

#[cfg(test)]
mod tests {
    use zenui_style::cascade::{
        AspectRatioVal, CapabilityMatrix, Compose, ComposeInput, Environment, Facts, Inherited,
        InlineDecl, NodeFacts, Resolve, ResolveInput, ThemeGeneration,
    };

    use super::aspect_ratio_recipe;

    #[test]
    fn aspect_ratio_recipe_resolves_custom_property_ratio() {
        let sheet = aspect_ratio_recipe();
        assert!(sheet.is_compiled());
        let env = Environment::new();
        let set = Compose::run(ComposeInput::new().with_recipe(sheet)).unwrap();
        let mut facts = NodeFacts::new("view").with_attr("data-slot", "aspect-ratio");
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        let inline =
            InlineDecl::parse_single_property("--ratio", "1.7777778", CapabilityMatrix::CURRENT)
                .expect("parse --ratio");
        let resolved = Resolve::run_with_extra_inline(
            ResolveInput::new(
                set,
                &Facts::standalone(facts),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            &inline,
        )
        .expect("resolve aspect ratio")
        .style;
        let ratio = match resolved.layout.aspect_ratio {
            AspectRatioVal::Ratio(n, d) | AspectRatioVal::AutoRatio(n, d) => {
                n.to_f64() / d.to_f64()
            }
            AspectRatioVal::Auto => panic!("aspect-(--ratio) must resolve concrete aspect_ratio"),
        };
        assert!(
            (ratio - (16.0_f64 / 9.0)).abs() < 1e-4,
            "expected ~16/9, got {ratio}"
        );
    }
}
