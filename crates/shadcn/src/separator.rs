//! shadcn `--base ui-sdk`（nova 风格）的 `Separator` 皮肤部件与配方表。
//!
//! 行为、方向语义（`role="separator"` / `aria-orientation`）与装饰跳过（`role="spacer"` +
//! `aria-hidden="true"`）全部委托给无样式 [`zenui_ui::Separator`]，本模块只附加
//! `data-slot="separator"` 与编译期 nova 配方表（`Origin::Components`）。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::Separator as UiSeparator;
pub use zenui_ui::SeparatorOrientation;
use zenui_view::{ClassInput, PartContext, PartRenderer, attr};

/// `Separator` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn separator_recipe(orientation: SeparatorOrientation) -> &'static Sheet {
    match orientation {
        SeparatorOrientation::Horizontal => recipe!(
            root = ::zenui_runtime;
            "bg-border forced-colors:bg-[ButtonBorder] shrink-0 data-[orientation=horizontal]:h-px data-[orientation=horizontal]:w-full"
        ),
        SeparatorOrientation::Vertical => recipe!(
            root = ::zenui_runtime;
            "bg-border forced-colors:bg-[ButtonBorder] shrink-0 data-[orientation=vertical]:w-px data-[orientation=vertical]:self-stretch"
        ),
    }
}

/// shadcn nova 皮肤的 `Separator` 部件。
///
/// 组合 [`separator_recipe`] 与无样式 [`zenui_ui::Separator`]：默认发布语义 `role="separator"`
/// 与 `aria-orientation`，设置 `decorative={true}` 时发布 `role="spacer"` + `aria-hidden="true"`
/// 从辅助功能树跳过；支持 `class`（`Origin::Utilities` 覆写）与多态 `render`。
#[component(root = ::zenui_runtime)]
pub fn Separator(
    #[optional] orientation: SeparatorOrientation,
    #[optional] decorative: bool,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "separator"))
        .sheet(separator_recipe(orientation))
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
        <UiSeparator
            orientation={orientation}
            decorative={decorative}
            render={composed_render}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        AlignVal, Compose, ComposeInput, Environment, Facts, FixedPercent, ForcedColorsPref,
        Inherited, LengthPercentage, NodeFacts, Resolve, ResolveInput, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{SeparatorOrientation, separator_recipe};

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px size, got {other:?}"),
        }
    }

    #[test]
    fn separator_recipes_compile_and_resolve_horizontal_and_vertical_metrics() {
        let mut env = Environment::new();
        let theme = Theme::light();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let expected_border = theme.color(ColorToken::Border).expect("border");

        for orientation in SeparatorOrientation::ALL {
            let sheet = separator_recipe(orientation);
            assert!(
                sheet.is_compiled(),
                "{orientation:?} recipe must be compiled"
            );
            let set = Compose::run(ComposeInput::new().with_recipe(sheet)).expect("compose");
            let mut facts = NodeFacts::new("view")
                .with_attr("data-slot", "separator")
                .with_attr("data-orientation", orientation.as_str());
            for &tok in sheet.tokens().unwrap_or(&[]) {
                facts = facts.with_class(tok);
            }
            let style = Resolve::run_with_written(ResolveInput::new(
                set,
                &Facts::standalone(facts),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve separator")
            .style;
            assert_eq!(style.paint.background_color.0, expected_border);
            match orientation {
                SeparatorOrientation::Horizontal => {
                    assert!((size_px(style.layout.height) - 1.0).abs() < 0.05);
                    assert_eq!(
                        style.layout.width,
                        SizeValue::Length(LengthPercentage::Percent(FixedPercent::HUNDRED))
                    );
                }
                SeparatorOrientation::Vertical => {
                    assert!((size_px(style.layout.width) - 1.0).abs() < 0.05);
                    assert_eq!(
                        style.layout.height,
                        SizeValue::Auto,
                        "vertical separator keeps height: auto so Flexbox self-stretch works in auto-height rows"
                    );
                    assert_eq!(style.layout.align_self, AlignVal::Stretch);
                }
            }

            // forced-colors: active 下保持可见 ButtonBorder，不坍缩为 Canvas。
            let mut hc_env = env.clone();
            hc_env.forced_colors = ForcedColorsPref::Active;
            let mut hc_facts = NodeFacts::new("view")
                .with_attr("data-slot", "separator")
                .with_attr("data-orientation", orientation.as_str());
            for &tok in sheet.tokens().unwrap_or(&[]) {
                hc_facts = hc_facts.with_class(tok);
            }
            let hc_style = Resolve::run_with_written(ResolveInput::new(
                set,
                &Facts::standalone(hc_facts),
                &Inherited::root(&hc_env),
                &hc_env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve forced-colors separator")
            .style;
            assert_eq!(
                hc_style.paint.background_color,
                hc_env.system_colors.button_border
            );
            assert_ne!(hc_style.paint.background_color, hc_env.system_colors.canvas);
        }
        assert_eq!(SeparatorOrientation::Horizontal.as_str(), "horizontal");
        assert_eq!(SeparatorOrientation::Vertical.as_str(), "vertical");
    }
}
