//! shadcn `--base ui-sdk`（nova 风格）的 `Kbd` 与 `KbdGroup` 皮肤部件及配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/kbd.tsx` 与 `style-nova.css`：
//! - `Kbd` 发布 `role="kbd"`（UIA 映射 `ControlType::Text`）与 `data-slot="kbd"`，
//!   在 `data-slot="tooltip-content"` 浮层内通过 `in-data-[slot=tooltip-content]:*` 自动切换高对比反色表面；
//! - `KbdGroup` 发布 `data-slot="kbd-group"` 并水平排列多个按键提示；
//! - 两者均支持 `class`（`Origin::Utilities` 覆写）、多态 `render` 与任意子节点（文本或图标+文本）。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::Role;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr, semantic_role};

/// `Kbd` 单个按键帽的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn kbd_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "pointer-events-none flex w-fit shrink-0 items-center justify-center select-none bg-muted text-muted-foreground in-data-[slot=tooltip-content]:bg-background/20 in-data-[slot=tooltip-content]:text-background dark:in-data-[slot=tooltip-content]:bg-background/10 h-5 min-w-5 gap-1 rounded-sm px-1 text-xs font-medium forced-colors:border forced-colors:border-border [&_icon:not([class*='size-'])]:size-3"
    )
}

/// `KbdGroup` 按键组合容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn kbd_group_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex w-fit items-center gap-1"
    )
}

/// shadcn nova 皮肤的 `Kbd` 按键提示部件。
#[component(root = ::zenui_runtime)]
pub fn Kbd(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Kbd))
        .attr(attr("data-slot", "kbd"))
        .sheet(kbd_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `KbdGroup` 按键组合容器。
#[component(root = ::zenui_runtime)]
pub fn KbdGroup(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "kbd-group"))
        .sheet(kbd_group_recipe())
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
        ColorSchemePref, Compose, ComposeInput, ElementTree, Environment, Facts, FontFamilyId,
        ForcedColorsPref, Inherited, LengthPercentage, NodeFacts, PointerEventsVal, Resolve,
        ResolveInput, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use super::{kbd_group_recipe, kbd_recipe};

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px size, got {other:?}"),
        }
    }

    #[test]
    fn kbd_adapts_surface_inside_tooltip_content_and_keeps_pointer_events_none() {
        assert!(kbd_recipe().is_compiled());
        assert!(kbd_group_recipe().is_compiled());

        let mut env = themed_env(Theme::light());
        env.registered_fonts = Some(Arc::from([String::from("AppDeliveredFont")]));
        let set = Compose::run(ComposeInput::new().with_recipe(kbd_recipe())).unwrap();

        let make_kbd_facts = || {
            let mut f = NodeFacts::new("view")
                .with_attr("role", "kbd")
                .with_attr("data-slot", "kbd");
            for &tok in kbd_recipe().tokens().unwrap_or(&[]) {
                f = f.with_class(tok);
            }
            f
        };

        let standalone = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(make_kbd_facts()),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("standalone kbd")
        .style;
        assert_eq!(standalone.props.pointer_events, PointerEventsVal::None);
        assert_eq!(
            standalone.text.font_family,
            FontFamilyId::DEFAULT_SANS,
            "Kbd must inherit the app's configured font family instead of overriding with generic sans-serif"
        );
        assert!((size_px(standalone.layout.height) - 20.0).abs() < 0.05);
        assert!((size_px(standalone.layout.min_width) - 20.0).abs() < 0.05);
        assert!(standalone.layout.border_width.top.to_f64_px().abs() < 0.01);

        let mut hc_env = env.clone();
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_style = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(make_kbd_facts()),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc kbd")
        .style;
        assert!(
            (hc_style.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05,
            "forced-colors Kbd must paint a 1px system border"
        );

        let mut tree = ElementTree::new();
        let tooltip = tree
            .add_node(
                None,
                NodeFacts::new("view").with_attr("data-slot", "tooltip-content"),
            )
            .expect("tooltip");
        let kbd_in_tip = tree.add_node(Some(tooltip), make_kbd_facts()).expect("kbd");
        let tree = Arc::new(tree);
        let inside_tooltip = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::in_tree(Arc::clone(&tree), kbd_in_tip),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("tooltip kbd")
        .style;
        assert_ne!(
            standalone.paint.background_color, inside_tooltip.paint.background_color,
            "in-data-[slot=tooltip-content] must switch Kbd background"
        );
        assert_ne!(
            standalone.text.color, inside_tooltip.text.color,
            "in-data-[slot=tooltip-content] must switch Kbd foreground"
        );

        let mut dark_env = themed_env(Theme::dark());
        dark_env.color_scheme = ColorSchemePref::Dark;
        let dark_inside_tooltip = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::in_tree(Arc::clone(&tree), kbd_in_tip),
            &Inherited::root(&dark_env),
            &dark_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("dark tooltip kbd")
        .style;
        assert_ne!(
            inside_tooltip.paint.background_color, dark_inside_tooltip.paint.background_color,
            "dark:in-data-[slot=tooltip-content]:bg-background/10 must resolve a distinct dark tooltip surface"
        );
    }
}
