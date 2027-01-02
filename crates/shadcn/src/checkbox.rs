//! shadcn `--base ui-sdk`（nova 风格）的 `Checkbox` 皮肤部件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/checkbox.tsx` 与 `style-nova.css`：
//! - 全部交互行为、三态语义（`Unchecked` / `Checked` / `Indeterminate`）、Space 键盘与
//!   Windows UIA `TogglePattern` 委托给无样式 [`zenui_ui::Checkbox`] 与 [`zenui_ui::CheckboxIndicator`]；
//! - 本模块仅提供 `data-slot="checkbox"` / `data-slot="checkbox-indicator"`、编译期 nova
//!   配方表（`Origin::Components`）、勾选/部分选中图标切换与高对比度（`forced-colors: active`）适配；
//! - 规范行为类型（`CheckedState`、`CheckboxValue`、`CheckboxContext`、`CheckboxController`）
//!   仅由 `zenui::ui` 导出（ADR-0068 单一规范路径）。

use zenui_macro::{component, recipe, view};
use zenui_runtime::memo;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolChange, BoolProp, Checkbox as UiCheckbox, CheckboxContext, CheckboxController,
    CheckboxIndicator as UiCheckboxIndicator, CheckboxValue, CheckedState,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, Read, attr};

/// `Checkbox` 根元素的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn checkbox_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "peer relative flex size-4 shrink-0 items-center justify-center rounded-[min(var(--radius-sm),4px)] border border-input bg-transparent dark:bg-input/30 outline-none transition-colors group-has-disabled/field:opacity-50 focus-visible:border-ring focus-visible:ring-focus focus-visible:ring-ring/50 group-has-[>[data-slot=field]]/field-label:focus-visible:ring-0 group-has-[>[data-slot=field]]/field-label:focus-visible:[box-shadow:none] aria-invalid:border-destructive aria-invalid:ring-focus aria-invalid:ring-destructive/20 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40 aria-invalid:aria-checked:border-primary aria-invalid:data-indeterminate:border-primary data-checked:bg-primary data-checked:text-primary-foreground data-checked:border-primary dark:data-checked:bg-primary data-indeterminate:bg-primary data-indeterminate:text-primary-foreground data-indeterminate:border-primary dark:data-indeterminate:bg-primary disabled:cursor-not-allowed disabled:opacity-50 forced-colors:border-border forced-colors:data-checked:bg-[Highlight] forced-colors:data-checked:text-[HighlightText] forced-colors:data-checked:border-[Highlight] forced-colors:data-indeterminate:bg-[Highlight] forced-colors:data-indeterminate:text-[HighlightText] forced-colors:data-indeterminate:border-[Highlight] forced-colors:aria-invalid:aria-checked:border-[Highlight] forced-colors:aria-invalid:data-indeterminate:border-[Highlight]"
    )
}

/// `CheckboxIndicator` 指示器槽的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn checkbox_indicator_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "grid place-content-center text-current transition-none [&>icon]:size-3.5"
    )
}

/// shadcn nova 皮肤的 `Checkbox` 组件（支持三态勾选与部分选中图标）。
#[allow(
    clippy::too_many_arguments,
    unused_braces,
    reason = "component props are passed as named builder fields and view! macro expressions use braces"
)]
#[component(root = ::zenui_runtime)]
pub fn Checkbox(
    #[optional] context: Option<CheckboxContext>,
    #[optional] checked: Option<CheckboxValue>,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] on_checked_change: Option<BoolChange>,
    #[optional] controller: Option<CheckboxController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let ctx = match context {
        Some(ctx) => ctx,
        None => CheckboxContext::with_options(
            checked.unwrap_or_default(),
            disabled,
            read_only,
            required,
            on_checked_change,
        ),
    };
    let skin = PartContext::new()
        .attr(attr("data-slot", "checkbox"))
        .sheet(checkbox_recipe())
        .class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        }),
    };

    let state_r = ctx.state();
    let hide_check = {
        let s = state_r.clone();
        Read::from(memo(move || {
            !s.read_tracked().is_ok_and(CheckedState::is_checked)
        }))
    };
    let hide_minus = Read::from(memo(move || {
        !state_r
            .read_tracked()
            .is_ok_and(CheckedState::is_indeterminate)
    }));
    let indicator_children = Children::from(move || {
        let ind_skin = PartContext::new()
            .attr(attr("data-slot", "checkbox-indicator"))
            .sheet(checkbox_indicator_recipe());
        let ind_render = PartRenderer::from(move |base_part: PartContext| {
            let merged = ind_skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        });
        view! {
            root = ::zenui_runtime;
            <UiCheckboxIndicator context={ctx} render={ind_render}>
                <icon glyph={zenui_icons_lucide::CHECK} data:hidden={hide_check} class="size-3.5 data-hidden:hidden" />
                <icon glyph={zenui_icons_lucide::MINUS} data:hidden={hide_minus} class="size-3.5 data-hidden:hidden" />
            </UiCheckboxIndicator>
        }
    });

    view! {
        root = ::zenui_runtime;
        <UiCheckbox
            context={ctx}
            controller={controller}
            render={composed_render}
            children={indicator_children}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        ColorSchemePref, Compose, ComposeInput, Environment, Facts, ForcedColorsPref, Inherited,
        LengthPercentage, NodeFacts, Resolve, ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{checkbox_indicator_recipe, checkbox_recipe};

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn checkbox_recipes_compile_and_resolve_checked_indeterminate_invalid_and_hc() {
        assert!(checkbox_recipe().is_compiled());
        assert!(checkbox_indicator_recipe().is_compiled());

        let theme = Theme::light();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let primary = theme.color(ColorToken::Primary).expect("primary");
        let destructive = theme.color(ColorToken::Destructive).expect("destructive");

        let set = Compose::run(ComposeInput::new().with_recipe(checkbox_recipe())).unwrap();

        let checked = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "checkbox")
                    .with_attr("data-slot", "checkbox")
                    .with_attr("data-checked", ""),
                checkbox_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("checked checkbox")
        .style;
        assert_eq!(checked.paint.background_color.0, primary);
        assert!(matches!(
            checked.layout.width,
            SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - 16.0).abs() < 0.05
        ));

        let indet = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "checkbox")
                    .with_attr("data-slot", "checkbox")
                    .with_attr("data-indeterminate", ""),
                checkbox_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("indeterminate checkbox")
        .style;
        assert_eq!(indet.paint.background_color.0, primary);

        let invalid = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "checkbox")
                    .with_attr("data-slot", "checkbox")
                    .with_attr("aria-invalid", "true"),
                checkbox_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("invalid checkbox")
        .style;
        assert_eq!(invalid.paint.border_color.top.0, destructive);

        // 深色模式下 `dark:aria-invalid:border-destructive/50` 的变体位序高于 `data-indeterminate`，
        // 必须由 (0,3,0) 的 `aria-invalid:data-indeterminate:border-primary` 维持 primary 边框。
        let dark_theme = Theme::dark();
        let mut dark_env = Environment::new();
        dark_env.theme_vars = Arc::new(dark_theme.to_cascade_theme_vars());
        dark_env.color_scheme = ColorSchemePref::Dark;
        let dark_primary = dark_theme.color(ColorToken::Primary).expect("dark primary");
        let dark_invalid_indet = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "checkbox")
                    .with_attr("data-slot", "checkbox")
                    .with_attr("aria-invalid", "true")
                    .with_attr("data-indeterminate", ""),
                checkbox_recipe(),
            )),
            &Inherited::root(&dark_env),
            &dark_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("dark invalid indeterminate checkbox")
        .style;
        assert_eq!(
            dark_invalid_indet.paint.border_color.top.0, dark_primary,
            "dark aria-invalid indeterminate checkbox must beat dark:aria-invalid:border-destructive/50 and keep primary border"
        );

        let mut hc_env = env;
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_checked = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "checkbox")
                    .with_attr("data-slot", "checkbox")
                    .with_attr("aria-invalid", "true")
                    .with_attr("aria-checked", "true")
                    .with_attr("data-checked", ""),
                checkbox_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc checked invalid checkbox")
        .style;
        assert_eq!(
            hc_checked.paint.background_color,
            hc_env.system_colors.highlight
        );
        assert_eq!(
            hc_checked.paint.border_color.top, hc_env.system_colors.highlight,
            "forced-colors checked+invalid checkbox must keep Highlight border instead of HighlightText"
        );

        let hc_indet = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "checkbox")
                    .with_attr("data-slot", "checkbox")
                    .with_attr("aria-invalid", "true")
                    .with_attr("data-indeterminate", ""),
                checkbox_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc indeterminate invalid checkbox")
        .style;
        assert_eq!(
            hc_indet.paint.background_color,
            hc_env.system_colors.highlight
        );
        assert_eq!(
            hc_indet.paint.border_color.top, hc_env.system_colors.highlight,
            "forced-colors indeterminate+invalid checkbox must keep Highlight border"
        );
    }
}
