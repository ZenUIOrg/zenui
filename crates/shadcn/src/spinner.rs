//! shadcn `--base ui-sdk`（nova 风格）的 `Spinner` 皮肤部件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/spinner.tsx`：
//! - 默认渲染内建 Lucide `loader-2`（`Loader2Icon`）图标，附带 `data-slot="spinner"`、
//!   `role="status"`（UIA 映射 `ControlType::StatusBar` + `LiveRegion::Polite`）与默认
//!   `aria:label="Loading"`；
//! - 调用方可通过 `aria:label="..."` 覆盖播报名称、通过 `aria:hidden={true}` 转为纯装饰图标、
//!   通过 `class`（如 `size-6 text-primary`）覆盖尺寸与颜色，或通过 `render` 替换为任意自定义图标。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::Role;
use zenui_view::{ClassInput, PartContext, PartRenderer, attr, semantic_label, semantic_role};

/// `Spinner` 的编译期 nova 配方表（`Origin::Components`）。
///
/// 使用 `w-4 h-4` 而非 `size-4` 以保持默认 16×16 尺寸，同时允许父级按钮的
/// `[&_icon:not([class*='size-'])]:size-*` 在 `ButtonSize::Xs`/`Sm` 下自动缩小，
/// 且调用方显式传 `class="size-6"` 时仍按 `Origin::Utilities` 与 `size-` 豁免胜出。
#[must_use]
pub fn spinner_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "w-4 h-4 animate-spin"
    )
}

/// shadcn nova 皮肤的 `Spinner` 旋转指示器部件。
#[component(root = ::zenui_runtime)]
pub fn Spinner(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let part = PartContext::new()
        .attr(attr("data-slot", "spinner"))
        .attr(semantic_role(Role::Status))
        .attr(semantic_label("Loading"))
        .sheet(spinner_recipe())
        .class_input(class);
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <icon glyph={zenui_icons_lucide::LOADER_2} part={part} /> }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        BuiltinAnimationVal, Compose, ComposeInput, Environment, Facts, Inherited,
        LengthPercentage, NodeFacts, Resolve, ResolveInput, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use super::spinner_recipe;

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px size, got {other:?}"),
        }
    }

    #[test]
    fn spinner_recipe_sets_size_4_and_spin_with_utility_override() {
        assert!(spinner_recipe().is_compiled());
        let mut env = Environment::new();
        env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());

        let mut facts = NodeFacts::new("icon").with_attr("data-slot", "spinner");
        for &tok in spinner_recipe().tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        let set = Compose::run(ComposeInput::new().with_recipe(spinner_recipe())).unwrap();
        let style = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(facts.clone()),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve spinner")
        .style;
        assert!((size_px(style.layout.width) - 16.0).abs() < 0.05);
        assert!((size_px(style.layout.height) - 16.0).abs() < 0.05);
        assert_eq!(
            style
                .effects
                .as_deref()
                .map_or(BuiltinAnimationVal::None, |e| e.builtin_animation),
            BuiltinAnimationVal::Spin
        );

        let caller_sheet = zenui_macro::recipe!(root = ::zenui_runtime; "size-6");
        let override_set = Compose::run(
            ComposeInput::new()
                .with_recipe(spinner_recipe())
                .with_caller(caller_sheet),
        )
        .unwrap();
        let overridden = Resolve::run_with_written(ResolveInput::new(
            override_set,
            &Facts::standalone(facts.clone().with_class("size-6")),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve sized spinner")
        .style;
        assert!((size_px(overridden.layout.width) - 24.0).abs() < 0.05);
        assert!((size_px(overridden.layout.height) - 24.0).abs() < 0.05);
    }

    #[cfg(feature = "button")]
    #[test]
    fn spinner_inside_xs_button_scales_down_to_12px() {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());
        let set = Compose::run(ComposeInput::new().with_recipe(spinner_recipe())).unwrap();
        let mut facts = NodeFacts::new("icon").with_attr("data-slot", "spinner");
        for &tok in spinner_recipe().tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }

        // 嵌入 ButtonSize::Xs 时应随父级 [&_icon:not([class*='size-'])]:size-3 自动缩为 12×12。
        let [btn_base, btn_var, btn_xs] =
            crate::button::button_variants(crate::ButtonVariant::Default, crate::ButtonSize::Xs);
        let btn_set = Compose::run(
            ComposeInput::new()
                .with_recipe(btn_base)
                .with_recipe(btn_var)
                .with_recipe(btn_xs),
        )
        .unwrap();
        let btn_desc = btn_set.descendant_component_sheets();
        let mut tree = zenui_style::cascade::ElementTree::new();
        let mut btn_facts = NodeFacts::new("button");
        for sheet in [btn_base, btn_var, btn_xs] {
            for &tok in sheet.tokens().unwrap_or(&[]) {
                btn_facts = btn_facts.with_class(tok);
            }
        }
        let btn_id = tree.add_node(None, btn_facts).unwrap();
        let spin_id = tree.add_node(Some(btn_id), facts).unwrap();
        let tree = Arc::new(tree);
        let inside_xs = Resolve::run_with_written(
            ResolveInput::new(
                set,
                &Facts::in_tree(tree, spin_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_ancestor_components(&btn_desc),
        )
        .expect("spinner inside ButtonSize::Xs")
        .style;
        assert!(
            (size_px(inside_xs.layout.width) - 12.0).abs() < 0.05,
            "Spinner inside ButtonSize::Xs must scale down to 12px via parent [&_icon:not([class*='size-'])]:size-3"
        );
    }
}
