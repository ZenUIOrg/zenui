//! shadcn `--base ui-sdk`（nova 风格）的 `RadioGroup` 与 `RadioGroupItem` 皮肤部件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/radio-group.tsx` 与 `style-nova.css`：
//! - 全部 roving 焦点、字符串键单选状态机、自动激活与 Windows UIA `Selection` / `SelectionItem`
//!   契约委托给无样式 [`zenui_ui::RadioGroup`]、[`zenui_ui::Radio`] 与 [`zenui_ui::RadioIndicator`]；
//! - 本模块仅提供 `data-slot="radio-group"` / `data-slot="radio-group-item"` /
//!   `data-slot="radio-group-indicator"` 与编译期 nova 配方表（`Origin::Components`）；
//! - 规范行为类型（`RadioGroupContext`、`RadioGroupContextBuilder`、`RadioGroupController`、
//!   `RadioOrientation`、`RadioValue`）仅由 `zenui::ui` 导出（ADR-0068）。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolProp, Radio as UiRadio, RadioGroup as UiRadioGroup, RadioGroupContext,
    RadioGroupController, RadioIndicator as UiRadioIndicator,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// `RadioGroup` 容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn radio_group_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "grid gap-2 w-full data-[orientation=horizontal]:flex data-[orientation=horizontal]:flex-row data-[orientation=horizontal]:flex-wrap data-[orientation=horizontal]:items-center data-[orientation=horizontal]:gap-4"
    )
}

/// `RadioGroupItem` 单选圆钮的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn radio_group_item_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/radio-group-item peer relative flex size-4 aspect-square shrink-0 items-center justify-center rounded-full border border-input bg-transparent dark:bg-input/30 outline-none focus-visible:border-ring focus-visible:ring-focus focus-visible:ring-ring/50 group-has-[>[data-slot=field]]/field-label:focus-visible:ring-0 group-has-[>[data-slot=field]]/field-label:focus-visible:[box-shadow:none] aria-invalid:border-destructive aria-invalid:ring-focus aria-invalid:ring-destructive/20 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40 data-checked:bg-primary data-checked:text-primary-foreground data-checked:border-primary dark:data-checked:bg-primary aria-invalid:data-checked:border-primary disabled:cursor-not-allowed disabled:opacity-50 forced-colors:border-border forced-colors:data-checked:bg-[Highlight] forced-colors:data-checked:border-[Highlight] forced-colors:aria-invalid:data-checked:border-[Highlight]"
    )
}

/// `RadioGroupIndicator` 内圈容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn radio_group_indicator_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex size-full items-center justify-center"
    )
}

/// `RadioGroupItem` 内部实心圆点的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn radio_group_indicator_icon_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "size-2 rounded-full bg-primary-foreground forced-colors:bg-[HighlightText]"
    )
}

/// shadcn nova 皮肤的 `RadioGroup` 容器。
#[component(root = ::zenui_runtime)]
pub fn RadioGroup(
    context: RadioGroupContext,
    #[optional] controller: Option<RadioGroupController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "radio-group"))
        .sheet(radio_group_recipe())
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
    view! {
        root = ::zenui_runtime;
        <UiRadioGroup
            context={context}
            controller={controller}
            render={composed_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `RadioGroupItem` 单选圆钮。
#[component(root = ::zenui_runtime)]
pub fn RadioGroupItem(
    context: RadioGroupContext,
    value: impl Into<String>,
    #[optional] disabled: BoolProp,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let value: String = value.into();
    let skin = PartContext::new()
        .attr(attr("data-slot", "radio-group-item"))
        .sheet(radio_group_item_recipe())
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

    let ind_val = value.clone();
    let indicator_children = Children::from(move || {
        let ind_skin = PartContext::new()
            .attr(attr("data-slot", "radio-group-indicator"))
            .sheet(radio_group_indicator_recipe());
        let ind_render = PartRenderer::from(move |base_part: PartContext| {
            let merged = ind_skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        });
        let dot_part = PartContext::new()
            .attr(attr("data-slot", "radio-group-indicator-icon"))
            .sheet(radio_group_indicator_icon_recipe());
        view! {
            root = ::zenui_runtime;
            <UiRadioIndicator context={context} value={ind_val} render={ind_render}>
                <view role="presentation" part={dot_part} />
            </UiRadioIndicator>
        }
    });

    view! {
        root = ::zenui_runtime;
        <UiRadio
            context={context}
            value={value}
            disabled={disabled}
            render={composed_render}
            children={indicator_children}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        Compose, ComposeInput, DisplayVal, Environment, Facts, ForcedColorsPref, Inherited,
        LengthPercentage, NodeFacts, Resolve, ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        radio_group_indicator_icon_recipe, radio_group_indicator_recipe, radio_group_item_recipe,
        radio_group_recipe,
    };

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn radio_group_recipes_compile_and_resolve_grid_checked_invalid_and_hc() {
        for sheet in [
            radio_group_recipe(),
            radio_group_item_recipe(),
            radio_group_indicator_recipe(),
            radio_group_indicator_icon_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }

        let theme = Theme::light();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let primary = theme.color(ColorToken::Primary).expect("primary");
        let destructive = theme.color(ColorToken::Destructive).expect("destructive");

        let group_set =
            Compose::run(ComposeInput::new().with_recipe(radio_group_recipe())).unwrap();
        let group_style = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-slot", "radio-group"),
                radio_group_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("radio group")
        .style;
        assert_eq!(group_style.layout.display, DisplayVal::Grid);

        let horiz_group = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "radio-group")
                    .with_attr("data-orientation", "horizontal"),
                radio_group_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("horizontal radio group")
        .style;
        assert_eq!(horiz_group.layout.display, DisplayVal::Flex);

        let ind_set =
            Compose::run(ComposeInput::new().with_recipe(radio_group_indicator_recipe())).unwrap();
        let ind_style = Resolve::run_with_written(ResolveInput::new(
            ind_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-slot", "radio-group-indicator"),
                radio_group_indicator_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("radio indicator")
        .style;
        assert!(
            matches!(
                ind_style.layout.width,
                SizeValue::Length(LengthPercentage::Percent(p))
                    if p == zenui_style::cascade::FixedPercent::HUNDRED
            ),
            "RadioGroupIndicator must use size-full to fit cleanly inside the 14px inner box"
        );

        let item_set =
            Compose::run(ComposeInput::new().with_recipe(radio_group_item_recipe())).unwrap();
        let checked = Resolve::run_with_written(ResolveInput::new(
            item_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "radio")
                    .with_attr("data-slot", "radio-group-item")
                    .with_attr("data-checked", ""),
                radio_group_item_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("checked radio item")
        .style;
        assert_eq!(checked.paint.background_color.0, primary);
        assert!(matches!(
            checked.layout.width,
            SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - 16.0).abs() < 0.05
        ));

        let invalid = Resolve::run_with_written(ResolveInput::new(
            item_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "radio")
                    .with_attr("aria-invalid", "true"),
                radio_group_item_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("invalid radio item")
        .style;
        assert_eq!(invalid.paint.border_color.top.0, destructive);

        let mut hc_env = env;
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_checked = Resolve::run_with_written(ResolveInput::new(
            item_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "radio")
                    .with_attr("aria-invalid", "true")
                    .with_attr("data-checked", ""),
                radio_group_item_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc checked radio")
        .style;
        assert_eq!(
            hc_checked.paint.background_color,
            hc_env.system_colors.highlight
        );
        assert_eq!(
            hc_checked.paint.border_color.top,
            hc_env.system_colors.highlight
        );
    }
}
