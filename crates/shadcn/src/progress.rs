//! shadcn `--base ui-sdk`（nova 风格）的 `Progress` 5 部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/progress.tsx` 与 `style-nova.css`：
//! - 导出部件：`Progress`、`ProgressTrack`、`ProgressIndicator`、`ProgressLabel`、`ProgressValue`；
//! - 全部语义（`role="progressbar"`、只读 `RangeValue`、`indeterminate` 状态、`data-indeterminate` /
//!   `data-progressing` / `data-complete`、`--progress-value` 与百分比宽度）委托给无样式
//!   [`zenui_ui::Progress`] 家族；
//! - 默认调用 `<Progress value={...}>{children}</Progress>` 自动在子节点后渲染
//!   `<ProgressTrack><ProgressIndicator /></ProgressTrack>`；需要自定义轨道/指示器样式时可传入
//!   `custom_track={true}` 并手动组合 [`ProgressTrack`] / [`ProgressIndicator`]；
//! - 高对比度下轨道补 1px 系统边框、指示器采用 `forced-colors:bg-[Highlight]` 保持清晰填充对比。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    Progress as UiProgress, ProgressContext, ProgressIndicator as UiProgressIndicator,
    ProgressLabel as UiProgressLabel, ProgressTrack as UiProgressTrack,
    ProgressValue as UiProgressValue,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// `Progress` 根容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn progress_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex flex-wrap gap-3 w-full"
    )
}

/// `ProgressTrack` 轨道的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn progress_track_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "relative flex w-full shrink-0 items-center overflow-hidden bg-muted h-1 rounded-full forced-colors:border forced-colors:border-border"
    )
}

/// `ProgressIndicator` 填充条的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn progress_indicator_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "bg-primary h-full rounded-full transition-all data-[indeterminate=]:animate-pulse forced-colors:bg-[Highlight]"
    )
}

/// `ProgressLabel` 标签的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn progress_label_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-sm font-medium"
    )
}

/// `ProgressValue` 百分比数值的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn progress_value_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-muted-foreground ms-auto text-sm tabular-nums"
    )
}

/// shadcn nova 皮肤的 `Progress` 根部件。
///
/// 默认（`custom_track = false`）在调用方 `children`（如 [`ProgressLabel`] 与 [`ProgressValue`]）
/// 之后自动挂载 `<ProgressTrack><ProgressIndicator /></ProgressTrack>`，对齐 shadcn `progress.tsx`；
/// 设置 `custom_track={true}` 时不自动追加轨道，由调用方直接定制内部部件。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Progress(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] custom_track: bool,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut ctx = value.unwrap_or_default();
    if let Some(min) = min {
        ctx = ctx.min(min);
    }
    if let Some(max) = max {
        ctx = ctx.max(max);
    }
    let skin = PartContext::new()
        .attr(attr("data-slot", "progress"))
        .sheet(progress_recipe())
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
    let track_ctx = ctx.clone();
    let combined_children = if custom_track {
        children
    } else {
        Some(Children::from(move || -> MountResult<MountPlan> {
            let mut nodes = Vec::new();
            if let Some(children) = children {
                nodes.extend(children.mount()?.into_nodes());
            }
            let track: MountResult<MountPlan> = view! {
                root = ::zenui_runtime;
                <ProgressTrack value={track_ctx.clone()}>
                    <ProgressIndicator value={track_ctx} />
                </ProgressTrack>
            };
            nodes.extend(track?.into_nodes());
            Ok(MountPlan::new(nodes))
        }))
    };
    view! {
        root = ::zenui_runtime;
        <UiProgress
            value={ctx}
            render={composed_render}
            children={combined_children}
        />
    }
}

/// shadcn nova 皮肤的 `ProgressTrack` 轨道部件。
#[component(root = ::zenui_runtime)]
pub fn ProgressTrack(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "progress-track"))
        .sheet(progress_track_recipe())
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
        <UiProgressTrack
            value={value}
            min={min}
            max={max}
            render={composed_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `ProgressIndicator` 填充条部件。
#[component(root = ::zenui_runtime)]
pub fn ProgressIndicator(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "progress-indicator"))
        .sheet(progress_indicator_recipe())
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
        <UiProgressIndicator
            value={value}
            min={min}
            max={max}
            render={composed_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `ProgressLabel` 标签部件。
#[component(root = ::zenui_runtime)]
pub fn ProgressLabel(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "progress-label"))
        .sheet(progress_label_recipe())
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
        <UiProgressLabel
            value={value}
            min={min}
            max={max}
            render={composed_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `ProgressValue` 格式化数值部件。
#[component(root = ::zenui_runtime)]
pub fn ProgressValue(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "progress-value"))
        .sheet(progress_value_recipe())
        .class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = skin.merge(base_part);
            view! { root = ::zenui_runtime; <text part={merged} /> }
        }),
    };
    view! {
        root = ::zenui_runtime;
        <UiProgressValue
            value={value}
            min={min}
            max={max}
            render={composed_render}
            children={children}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        BuiltinAnimationVal, CascadeDirection, Compose, ComposeInput, Environment, Facts,
        ForcedColorsPref, Inherited, LengthPercentage, LengthPercentageOrAuto, NodeFacts, Resolve,
        ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use super::{
        progress_indicator_recipe, progress_label_recipe, progress_recipe, progress_track_recipe,
        progress_value_recipe,
    };

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn all_progress_recipes_compile_and_resolve_indeterminate_rtl_and_forced_colors() {
        for sheet in [
            progress_recipe(),
            progress_track_recipe(),
            progress_indicator_recipe(),
            progress_label_recipe(),
            progress_value_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }

        let mut env = Environment::new();
        env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());

        let track_set =
            Compose::run(ComposeInput::new().with_recipe(progress_track_recipe())).unwrap();
        let track_facts = attach(
            NodeFacts::new("view").with_attr("data-slot", "progress-track"),
            progress_track_recipe(),
        );
        let track_light = Resolve::run_with_written(ResolveInput::new(
            track_set,
            &Facts::standalone(track_facts.clone()),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("light track")
        .style;
        assert!(matches!(
            track_light.layout.height,
            SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - 4.0).abs() < 0.05
        ));
        assert_eq!(
            track_light.layout.overflow_x,
            zenui_style::cascade::OverflowVal::Hidden
        );
        assert_eq!(
            track_light.layout.overflow_y,
            zenui_style::cascade::OverflowVal::Hidden,
            "ProgressTrack must clip both axes cleanly without upgrading overflow-y to auto"
        );
        assert_eq!(track_light.layout.flex_shrink.to_f32(), 0.0);
        assert!(track_light.layout.border_width.top.to_f64_px().abs() < 0.01);

        let ind_set =
            Compose::run(ComposeInput::new().with_recipe(progress_indicator_recipe())).unwrap();
        let ind_det = Resolve::run_with_written(ResolveInput::new(
            ind_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "progress-indicator")
                    .with_attr("data-progressing", ""),
                progress_indicator_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("determinate indicator")
        .style;
        assert_eq!(
            ind_det
                .effects
                .as_deref()
                .map_or(BuiltinAnimationVal::None, |e| e.builtin_animation),
            BuiltinAnimationVal::None
        );

        let ind_indet = Resolve::run_with_written(ResolveInput::new(
            ind_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "progress-indicator")
                    .with_attr("data-indeterminate", ""),
                progress_indicator_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("indeterminate indicator")
        .style;
        assert_eq!(
            ind_indet
                .effects
                .as_deref()
                .map_or(BuiltinAnimationVal::None, |e| e.builtin_animation),
            BuiltinAnimationVal::Pulse
        );

        let mut hc_env = env.clone();
        hc_env.forced_colors = ForcedColorsPref::Active;
        let track_hc = Resolve::run_with_written(ResolveInput::new(
            track_set,
            &Facts::standalone(track_facts),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc track")
        .style;
        assert!((track_hc.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05);

        let ind_hc = Resolve::run_with_written(ResolveInput::new(
            ind_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-slot", "progress-indicator"),
                progress_indicator_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc indicator")
        .style;
        assert_eq!(
            ind_hc.paint.background_color, hc_env.system_colors.highlight,
            "forced-colors ProgressIndicator must use system Highlight fill"
        );

        // ProgressValue 的逻辑 `ms-auto` 在 RTL 下映射到 margin-right: auto。
        let mut rtl_env = env;
        rtl_env.direction = CascadeDirection::Rtl;
        let val_set =
            Compose::run(ComposeInput::new().with_recipe(progress_value_recipe())).unwrap();
        let mut val_facts = attach(
            NodeFacts::new("text").with_attr("data-slot", "progress-value"),
            progress_value_recipe(),
        );
        val_facts.direction = Some(CascadeDirection::Rtl);
        let val_rtl = Resolve::run_with_written(ResolveInput::new(
            val_set,
            &Facts::standalone(val_facts),
            &Inherited::root(&rtl_env),
            &rtl_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("rtl value")
        .style;
        assert_eq!(val_rtl.layout.margin.right, LengthPercentageOrAuto::Auto);
    }
}
