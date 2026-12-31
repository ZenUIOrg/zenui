//! shadcn `--base ui-sdk`（nova 风格）的 `Slider` 皮肤组件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/slider.tsx` 与 `style-nova.css`：
//! - 统一支持单值、双端范围与任意 N-thumb；全部拖拽几何、最小 thumb 间距、键盘步进、
//!   邻居有界 UIA `RangeValue` 与类型化百分比定位委托给无样式 [`zenui_ui::Slider`] 家族；
//! - 本模块提供 `Slider` 组件及 5 份编译期 nova 配方表（`slider_recipe`、`slider_control_recipe`、
//!   `slider_track_recipe`、`slider_indicator_recipe`、`slider_thumb_recipe`）；
//! - 规范行为类型（`SliderContext`、`SliderContextBuilder`、`SliderController`、`SliderValues`、
//!   `SliderOrientation`、`SliderThumbAlignment`、`SliderChange`、`SliderCommit`、`SliderRange` 等）
//!   仅由 `zenui::ui` 导出（ADR-0068）。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read, memo};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolProp, DirectionProp, Slider as UiSlider, SliderChange, SliderCommit, SliderContext,
    SliderControl as UiSliderControl, SliderController, SliderFormat,
    SliderIndicator as UiSliderIndicator, SliderOrientation, SliderThumb as UiSliderThumb,
    SliderThumbAlignment, SliderTrack as UiSliderTrack, SliderValues,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr, semantic_label};

/// `Slider` 根容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn slider_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "data-horizontal:w-full data-vertical:h-full"
    )
}

/// `SliderControl` 交互轨道区的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn slider_control_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "relative flex w-full items-center select-none data-disabled:opacity-50 data-horizontal:h-5 data-vertical:h-full data-vertical:min-h-40 data-vertical:w-5 data-vertical:flex-col"
    )
}

/// `SliderTrack` 轨道底槽的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn slider_track_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "relative grow overflow-hidden rounded-full bg-muted select-none data-horizontal:h-1 data-horizontal:w-full data-vertical:h-full data-vertical:w-1 forced-colors:border forced-colors:border-border"
    )
}

/// `SliderIndicator` 已选区间填充条的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn slider_indicator_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "bg-primary rounded-full select-none data-horizontal:h-full data-vertical:w-full forced-colors:bg-[Highlight]"
    )
}

/// `SliderThumb` 拖动柄的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn slider_thumb_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "block size-3 shrink-0 rounded-full border border-ring bg-white ring-ring/50 select-none transition-[color,box-shadow] hover:ring-focus focus-visible:ring-focus focus-visible:outline-hidden active:ring-focus disabled:pointer-events-none forced-colors:border-[ButtonText] forced-colors:bg-[Canvas]"
    )
}

/// shadcn nova 皮肤的统一 `Slider` 组件（自动按值长度渲染 1、2 或 N 个拖动柄）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Slider(
    #[optional] context: Option<SliderContext>,
    #[optional] value: Option<SliderValues>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] step: Option<f64>,
    #[optional] large_step: Option<f64>,
    #[optional] min_steps_between_thumbs: Option<u32>,
    #[optional] orientation: Option<SliderOrientation>,
    #[optional] direction: DirectionProp,
    #[optional] thumb_alignment: Option<SliderThumbAlignment>,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] format: Option<SliderFormat>,
    #[optional] on_value_change: Option<SliderChange>,
    #[optional] on_value_commit: Option<SliderCommit>,
    #[optional] thumb_labels: Option<Vec<String>>,
    #[optional] controller: Option<SliderController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let ctx = match context {
        Some(ctx) => ctx,
        None => {
            let mut b = SliderContext::builder(value.unwrap_or_default());
            if let Some(min) = min {
                b = b.min(min);
            }
            if let Some(max) = max {
                b = b.max(max);
            }
            if let Some(step) = step {
                b = b.step(step);
            }
            if let Some(large_step) = large_step {
                b = b.large_step(large_step);
            }
            if let Some(gap) = min_steps_between_thumbs {
                b = b.min_steps_between_thumbs(gap);
            }
            if let Some(orient) = orientation {
                b = b.orientation(orient);
            }
            b = b.direction(direction);
            if let Some(align) = thumb_alignment {
                b = b.thumb_alignment(align);
            }
            b = b.disabled(disabled).read_only(read_only).required(required);
            if let Some(fmt) = format {
                b = b.format(fmt);
            }
            if let Some(cb) = on_value_change {
                b = b.on_value_change(cb);
            }
            if let Some(cb) = on_value_commit {
                b = b.on_value_commit(cb);
            }
            b.build()
        }
    };

    let skin = PartContext::new()
        .attr(attr("data-slot", "slider"))
        .sheet(slider_recipe())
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

    let body = Children::from(move || {
        let control_skin = PartContext::new()
            .attr(attr("data-slot", "slider-control"))
            .sheet(slider_control_recipe());
        let control_render = PartRenderer::from(move |base_part: PartContext| {
            let merged = control_skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        });
        let labels = thumb_labels.clone();
        let control_children = Children::from(move || -> MountResult<MountPlan> {
            let mut nodes = Vec::with_capacity(2);
            let track_skin = PartContext::new()
                .attr(attr("data-slot", "slider-track"))
                .sheet(slider_track_recipe());
            let track_render = PartRenderer::from(move |base_part: PartContext| {
                let merged = track_skin.merge(base_part);
                view! { root = ::zenui_runtime; <view part={merged} /> }
            });
            let ind_skin = PartContext::new()
                .attr(attr("data-slot", "slider-range"))
                .sheet(slider_indicator_recipe());
            let ind_render = PartRenderer::from(move |base_part: PartContext| {
                let merged = ind_skin.merge(base_part);
                view! { root = ::zenui_runtime; <view part={merged} /> }
            });
            let track_plan: MountResult<MountPlan> = view! {
                root = ::zenui_runtime;
                <UiSliderTrack context={ctx} render={track_render}>
                    <UiSliderIndicator context={ctx} render={ind_render} />
                </UiSliderTrack>
            };
            nodes.extend(track_plan?.into_nodes());

            let labels_for_thumbs = labels.clone();
            let thumbs_plan = ctx.for_each_thumb(move |index| {
                let label_read: Read<String> = if let Some(explicit) = labels_for_thumbs
                    .as_ref()
                    .and_then(|list| list.get(index))
                    .cloned()
                {
                    Read::Static(explicit)
                } else {
                    let values_read = ctx.values();
                    Read::from(memo(move || {
                        let count = values_read
                            .clone()
                            .read_tracked()
                            .map_or(1, |v| v.len().max(1));
                        if count == 1 {
                            String::from("Slider")
                        } else if count == 2 {
                            if index == 0 {
                                String::from("Minimum")
                            } else {
                                String::from("Maximum")
                            }
                        } else {
                            format!("Thumb {}", index + 1)
                        }
                    }))
                };
                let thumb_skin = PartContext::new()
                    .attr(attr("data-slot", "slider-thumb"))
                    .sheet(slider_thumb_recipe())
                    .attr(semantic_label(label_read));
                let thumb_render = PartRenderer::from(move |base_part: PartContext| {
                    let merged = thumb_skin.merge(base_part);
                    view! { root = ::zenui_runtime; <view part={merged} /> }
                });
                view! {
                    root = ::zenui_runtime;
                    <UiSliderThumb
                        context={ctx}
                        index={index}
                        render={thumb_render}
                    />
                }
            })?;
            nodes.extend(thumbs_plan.into_nodes());
            Ok(MountPlan::new(nodes))
        });

        view! {
            root = ::zenui_runtime;
            <UiSliderControl
                context={ctx}
                render={control_render}
                children={control_children}
            />
        }
    });

    view! {
        root = ::zenui_runtime;
        <UiSlider
            context={ctx}
            controller={controller}
            render={composed_render}
            children={body}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        Compose, ComposeInput, Environment, Facts, ForcedColorsPref, Inherited, LengthPercentage,
        NodeFacts, Resolve, ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        slider_control_recipe, slider_indicator_recipe, slider_recipe, slider_thumb_recipe,
        slider_track_recipe,
    };

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn slider_recipes_compile_and_resolve_horizontal_vertical_thumb_and_hc() {
        for sheet in [
            slider_recipe(),
            slider_control_recipe(),
            slider_track_recipe(),
            slider_indicator_recipe(),
            slider_thumb_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }

        let theme = Theme::light();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let primary = theme.color(ColorToken::Primary).expect("primary");
        let muted = theme.color(ColorToken::Muted).expect("muted");

        let track_set =
            Compose::run(ComposeInput::new().with_recipe(slider_track_recipe())).unwrap();
        let h_track = Resolve::run_with_written(ResolveInput::new(
            track_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "slider-track")
                    .with_attr("data-horizontal", ""),
                slider_track_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("h track")
        .style;
        assert_eq!(h_track.paint.background_color.0, muted);
        assert!(matches!(
            h_track.layout.height,
            SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - 4.0).abs() < 0.05
        ));

        let v_track = Resolve::run_with_written(ResolveInput::new(
            track_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "slider-track")
                    .with_attr("data-vertical", ""),
                slider_track_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("v track")
        .style;
        assert!(matches!(
            v_track.layout.width,
            SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - 4.0).abs() < 0.05
        ));

        let ind_set =
            Compose::run(ComposeInput::new().with_recipe(slider_indicator_recipe())).unwrap();
        let ind_style = Resolve::run_with_written(ResolveInput::new(
            ind_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-horizontal", ""),
                slider_indicator_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("indicator")
        .style;
        assert_eq!(ind_style.paint.background_color.0, primary);

        let thumb_set =
            Compose::run(ComposeInput::new().with_recipe(slider_thumb_recipe())).unwrap();
        let thumb_style = Resolve::run_with_written(ResolveInput::new(
            thumb_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("role", "slider"),
                slider_thumb_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("thumb")
        .style;
        assert!(matches!(
            thumb_style.layout.width,
            SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - 12.0).abs() < 0.05
        ));

        // 禁用态由父 SliderControl 统一承担 opacity-50，SliderThumb 自身保持 opacity=1.0 避免 0.25 双重淡化。
        let disabled_thumb = Resolve::run_with_written(ResolveInput::new(
            thumb_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "slider")
                    .with_states(zenui_style::cascade::PseudoStateFlags::DISABLED),
                slider_thumb_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("disabled thumb")
        .style;
        assert!(
            (disabled_thumb.paint.opacity.to_f64() - 1.0).abs() < 0.01,
            "SliderThumb must not compound opacity-50 on top of SliderControl data-disabled:opacity-50"
        );
        assert_eq!(
            disabled_thumb.props.pointer_events,
            zenui_style::cascade::PointerEventsVal::None
        );

        let mut hc_env = env;
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_ind = Resolve::run_with_written(ResolveInput::new(
            ind_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-horizontal", ""),
                slider_indicator_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc indicator")
        .style;
        assert_eq!(
            hc_ind.paint.background_color,
            hc_env.system_colors.highlight
        );
    }
}
