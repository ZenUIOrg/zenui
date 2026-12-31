//! shadcn `--base ui-sdk`（nova 风格）的 `Switch` 皮肤部件、尺寸变体与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/switch.tsx` 与 `style-nova.css`：
//! - 全部二态行为、Space 键盘与 Windows UIA `TogglePattern` 委托给无样式
//!   [`zenui_ui::Switch`] 与 [`zenui_ui::SwitchThumb`]；
//! - 支持 `SwitchSize::Default`（`32 × 18.4px`，thumb `16px`）与 `SwitchSize::Sm`（`24 × 14px`，thumb `12px`）；
//! - 滑块位移同时覆盖 LTR（正向平移）与 RTL（反向平移），240Hz GPU 平滑过渡且在高对比度下保持清晰边框与系统高亮。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolChange, BoolProp, Switch as UiSwitch, SwitchContext, SwitchController,
    SwitchThumb as UiSwitchThumb, SwitchValue,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// `Switch` 的尺寸档位（镜像 `data-size="default" | "sm"`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SwitchSize {
    /// 标准尺寸（`32 × 18.4px`）。
    #[default]
    Default,
    /// 紧凑尺寸（`24 × 14px`）。
    Sm,
}

impl SwitchSize {
    /// 全部 2 种尺寸（供测试与 gallery 遍历）。
    pub const ALL: [Self; 2] = [Self::Default, Self::Sm];

    /// 写入 `data-size` 的规范文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Sm => "sm",
        }
    }
}

/// `Switch` 根轨道的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn switch_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "peer group/switch relative flex shrink-0 items-center rounded-full border border-transparent transition-all outline-none focus-visible:border-ring focus-visible:ring-focus focus-visible:ring-ring/50 group-has-[>[data-slot=field]]/field-label:focus-visible:ring-0 group-has-[>[data-slot=field]]/field-label:focus-visible:[box-shadow:none] aria-invalid:border-destructive aria-invalid:ring-focus aria-invalid:ring-destructive/20 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40 data-checked:bg-primary data-unchecked:bg-input dark:data-unchecked:bg-input/80 disabled:cursor-not-allowed disabled:opacity-50 data-disabled:cursor-not-allowed data-disabled:opacity-50 data-[size=default]:h-[18.4px] data-[size=default]:w-[32px] data-[size=sm]:h-[14px] data-[size=sm]:w-[24px] forced-colors:border-border forced-colors:data-checked:bg-[Highlight] forced-colors:data-checked:border-[Highlight]"
    )
}

/// `SwitchThumb` 滑块的编译期 nova 配方表（`Origin::Components`；LTR/RTL 双向位移）。
#[must_use]
pub fn switch_thumb_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "pointer-events-none block rounded-full ring-0 transition-transform bg-background dark:data-unchecked:bg-foreground dark:data-checked:bg-primary-foreground group-data-[size=default]/switch:size-4 group-data-[size=sm]/switch:size-3 data-unchecked:translate-x-0 ltr:data-checked:translate-x-[calc(100%-2px)] rtl:data-checked:-translate-x-[calc(100%-2px)] forced-colors:bg-[ButtonText] forced-colors:data-unchecked:bg-[ButtonText] forced-colors:data-checked:bg-[HighlightText]"
    )
}

/// shadcn nova 皮肤的 `Switch` 组件。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Switch(
    #[optional] context: Option<SwitchContext>,
    #[optional] checked: Option<SwitchValue>,
    #[optional] size: SwitchSize,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] on_checked_change: Option<BoolChange>,
    #[optional] controller: Option<SwitchController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let ctx = match context {
        Some(ctx) => ctx,
        None => SwitchContext::with_options(
            checked.unwrap_or_default(),
            disabled,
            read_only,
            required,
            on_checked_change,
        ),
    };
    let skin = PartContext::new()
        .attr(attr("data-slot", "switch"))
        .attr(attr("data-size", size.as_str()))
        .sheet(switch_recipe())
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

    let thumb_children = Children::from(move || {
        let thumb_skin = PartContext::new()
            .attr(attr("data-slot", "switch-thumb"))
            .sheet(switch_thumb_recipe());
        let thumb_render = PartRenderer::from(move |base_part: PartContext| {
            let merged = thumb_skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        });
        view! {
            root = ::zenui_runtime;
            <UiSwitchThumb context={ctx} render={thumb_render} />
        }
    });

    view! {
        root = ::zenui_runtime;
        <UiSwitch
            context={ctx}
            controller={controller}
            render={composed_render}
            children={thumb_children}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CascadeDirection, Compose, ComposeInput, ElementTree, Environment, Facts, ForcedColorsPref,
        Inherited, LengthPercentage, NodeFacts, Resolve, ResolveInput, Sheet, SizeValue,
        ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{SwitchSize, switch_recipe, switch_thumb_recipe};

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn switch_recipes_compile_and_resolve_sizes_states_rtl_and_forced_colors() {
        assert!(switch_recipe().is_compiled());
        assert!(switch_thumb_recipe().is_compiled());

        let theme = Theme::light();
        let primary = theme.color(ColorToken::Primary).expect("primary");
        let input_bg = theme.color(ColorToken::Input).expect("input");
        let root_set = Compose::run(ComposeInput::new().with_recipe(switch_recipe())).unwrap();
        let thumb_set =
            Compose::run(ComposeInput::new().with_recipe(switch_thumb_recipe())).unwrap();

        for (size, exp_w, exp_h, exp_thumb) in [
            (SwitchSize::Default, 32.0, 18.4, 16.0),
            (SwitchSize::Sm, 24.0, 14.0, 12.0),
        ] {
            let mut env = Environment::new();
            env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
            let mut tree = ElementTree::new();
            let root = tree
                .add_node(
                    None,
                    attach(
                        NodeFacts::new("view")
                            .with_attr("role", "switch")
                            .with_attr("data-slot", "switch")
                            .with_attr("data-size", size.as_str())
                            .with_attr("data-checked", ""),
                        switch_recipe(),
                    ),
                )
                .unwrap();
            let thumb = tree
                .add_node(
                    Some(root),
                    attach(
                        NodeFacts::new("view")
                            .with_attr("data-slot", "switch-thumb")
                            .with_attr("data-checked", ""),
                        switch_thumb_recipe(),
                    ),
                )
                .unwrap();
            let tree = Arc::new(tree);
            let root_style = Resolve::run_with_written(ResolveInput::new(
                root_set,
                &Facts::in_tree(Arc::clone(&tree), root),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("switch root")
            .style;
            assert_eq!(root_style.paint.background_color.0, primary);
            assert!(matches!(
                root_style.layout.width,
                SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - exp_w).abs() < 0.1
            ));
            assert!(matches!(
                root_style.layout.height,
                SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - exp_h).abs() < 0.1
            ));

            let thumb_style = Resolve::run_with_written(ResolveInput::new(
                thumb_set,
                &Facts::in_tree(Arc::clone(&tree), thumb),
                &Inherited::from_parent(&root_style),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("switch thumb")
            .style;
            assert!(matches!(
                thumb_style.layout.width,
                SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - exp_thumb).abs() < 0.1
            ));
        }

        // Unchecked + RTL + forced-colors
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let unchecked = Resolve::run_with_written(ResolveInput::new(
            root_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "switch")
                    .with_attr("data-size", "default")
                    .with_attr("data-unchecked", ""),
                switch_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("unchecked switch")
        .style;
        assert_eq!(unchecked.paint.background_color.0, input_bg);

        let mut ltr_facts = attach(
            NodeFacts::new("view")
                .with_attr("data-slot", "switch-thumb")
                .with_attr("data-checked", ""),
            switch_thumb_recipe(),
        );
        ltr_facts.direction = Some(CascadeDirection::Ltr);
        let ltr_thumb = Resolve::run_with_written(ResolveInput::new(
            thumb_set,
            &Facts::standalone(ltr_facts),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("ltr thumb")
        .style;
        let ltr_tx = ltr_thumb
            .effects
            .as_deref()
            .and_then(|e| e.translate)
            .expect("LTR checked switch thumb must resolve translate")
            .0
            .resolve_px(16.0);

        let mut rtl_env = env.clone();
        rtl_env.direction = CascadeDirection::Rtl;
        let mut rtl_facts = attach(
            NodeFacts::new("view")
                .with_attr("data-slot", "switch-thumb")
                .with_attr("data-checked", ""),
            switch_thumb_recipe(),
        );
        rtl_facts.direction = Some(CascadeDirection::Rtl);
        let rtl_thumb = Resolve::run_with_written(ResolveInput::new(
            thumb_set,
            &Facts::standalone(rtl_facts),
            &Inherited::root(&rtl_env),
            &rtl_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("rtl thumb")
        .style;
        let rtl_tx = rtl_thumb
            .effects
            .as_deref()
            .and_then(|e| e.translate)
            .expect("RTL checked switch thumb must resolve mirrored translate")
            .0
            .resolve_px(16.0);
        assert!(
            ltr_tx > 0.0 && rtl_tx < 0.0 && (ltr_tx + rtl_tx).abs() < 0.05,
            "RTL switch thumb translate must mirror LTR sign (ltr={ltr_tx}, rtl={rtl_tx})"
        );

        let mut hc_env = env;
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_root = Resolve::run_with_written(ResolveInput::new(
            root_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "switch")
                    .with_attr("data-checked", ""),
                switch_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc switch")
        .style;
        assert_eq!(
            hc_root.paint.background_color,
            hc_env.system_colors.highlight
        );

        // Dark + Unchecked + Forced-Colors 下 SwitchThumb 必须维持 ButtonText，不被 dark:data-unchecked:bg-foreground 覆盖成 Canvas 隐形。
        let mut dark_hc_env = Environment::new();
        dark_hc_env.theme_vars = Arc::new(Theme::dark().to_cascade_theme_vars());
        dark_hc_env.color_scheme = zenui_style::cascade::ColorSchemePref::Dark;
        dark_hc_env.forced_colors = ForcedColorsPref::Active;
        let dark_hc_thumb = Resolve::run_with_written(ResolveInput::new(
            thumb_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "switch-thumb")
                    .with_attr("data-unchecked", ""),
                switch_thumb_recipe(),
            )),
            &Inherited::root(&dark_hc_env),
            &dark_hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("dark hc unchecked thumb")
        .style;
        assert_eq!(
            dark_hc_thumb.paint.background_color, dark_hc_env.system_colors.button_text,
            "dark + forced-colors unchecked SwitchThumb must resolve ButtonText rather than Canvas"
        );
    }
}
