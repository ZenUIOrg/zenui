//! shadcn `--base ui-sdk`（nova 风格）的 `Skeleton` 皮肤部件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/skeleton.tsx` 与 `style-nova.css`（`.cn-skeleton`）：
//! - 发布 `data-slot="skeleton"`、`role="spacer"` 与 `aria-hidden="true"`，
//!   无条件跳过辅助功能树而不被读屏播报；
//! - 编译期配方表提供 `bg-muted rounded-md animate-pulse`，调用方通过 `class`（`Origin::Utilities`）
//!   自由指定任意尺寸、圆角（如 `rounded-full`）或静止覆写（`animate-none`）。

use zenui_macro::{component, recipe, view};
use zenui_runtime::Read;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, ClassInput, PartContext, PartRenderer, attr, semantic_role, semantic_state,
};

/// `Skeleton` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn skeleton_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "bg-muted rounded-md animate-pulse forced-colors:border forced-colors:border-border"
    )
}

/// shadcn nova 皮肤的 `Skeleton` 占位块部件。
#[component(root = ::zenui_runtime)]
pub fn Skeleton(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Spacer))
        .attr(semantic_state(AttrKey::AriaHidden, Read::Static(true)))
        .attr(attr("data-slot", "skeleton"))
        .sheet(skeleton_recipe())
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
    use std::sync::Arc;

    use zenui_style::cascade::{
        BuiltinAnimationVal, ColorRgba, Compose, ComposeInput, Environment, Facts,
        ForcedColorsPref, Inherited, NodeFacts, Resolve, ResolveInput, ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use super::skeleton_recipe;

    #[test]
    fn skeleton_recipe_applies_muted_pulse_and_yields_to_caller_utilities() {
        assert!(skeleton_recipe().is_compiled());
        let mut env = Environment::new();
        env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());

        let mut facts = NodeFacts::new("view").with_attr("data-slot", "skeleton");
        for &tok in skeleton_recipe().tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        let set = Compose::run(ComposeInput::new().with_recipe(skeleton_recipe())).unwrap();
        let style = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(facts.clone()),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve skeleton")
        .style;
        assert_eq!(
            style
                .effects
                .as_deref()
                .map_or(BuiltinAnimationVal::None, |e| e.builtin_animation),
            BuiltinAnimationVal::Pulse
        );
        assert_ne!(style.paint.background_color, ColorRgba::TRANSPARENT);
        assert!(
            style.layout.border_width.top.to_f64_px().abs() < 0.01,
            "Light/Dark skeleton keeps 0px border"
        );

        let mut hc_env = env.clone();
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_style = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(facts.clone()),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve high-contrast skeleton")
        .style;
        assert!(
            (hc_style.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05,
            "forced-colors skeleton must draw a visible 1px system border"
        );

        let caller_sheet = zenui_macro::recipe!(root = ::zenui_runtime; "animate-none");
        let override_set = Compose::run(
            ComposeInput::new()
                .with_recipe(skeleton_recipe())
                .with_caller(caller_sheet),
        )
        .unwrap();
        let mut override_facts = facts;
        override_facts = override_facts.with_class("animate-none");
        let overridden = Resolve::run_with_written(ResolveInput::new(
            override_set,
            &Facts::standalone(override_facts),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve overridden skeleton")
        .style;
        assert_eq!(
            overridden
                .effects
                .as_deref()
                .map_or(BuiltinAnimationVal::None, |e| e.builtin_animation),
            BuiltinAnimationVal::None,
            "caller utility animate-none must override components-origin animate-pulse"
        );
    }
}
