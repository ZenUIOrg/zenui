//! shadcn `--base ui-sdk`（nova 风格）的 `Toggle` 皮肤部件、变体与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/toggle.tsx` 与 `style-nova.css`：
//! - 导出 `Toggle`、`ToggleVariant`（2 变体：`Default` / `Outline`）、`ToggleSize`（3 尺寸：
//!   `Default` / `Sm` / `Lg`）、`toggle_variants` 与 `toggle_variants_part`；
//! - 全部交互行为、原生 `<button type="button">` 键盘激活、`aria-pressed` 与 Windows UIA
//!   `TogglePattern` 委托给无样式 [`zenui_ui::Toggle`]。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{BoolChange, BoolProp, Toggle as UiToggle, ToggleController, ToggleValue};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// `Toggle` 的视觉变体。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToggleVariant {
    /// 透明背景，悬停与按下时浮现 `bg-muted`。
    #[default]
    Default,
    /// 带 1px `border-input` 描边。
    Outline,
}

impl ToggleVariant {
    /// 全部 2 种变体。
    pub const ALL: [Self; 2] = [Self::Default, Self::Outline];

    /// 写入 `data-variant` 的规范文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Outline => "outline",
        }
    }
}

/// `Toggle` 的尺寸档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToggleSize {
    /// 标准高度（`h-8 min-w-8`，32px）。
    #[default]
    Default,
    /// 紧凑高度（`h-7 min-w-7`，28px）。
    Sm,
    /// 宽松高度（`h-9 min-w-9`，36px）。
    Lg,
}

impl ToggleSize {
    /// 全部 3 种尺寸。
    pub const ALL: [Self; 3] = [Self::Default, Self::Sm, Self::Lg];

    /// 写入 `data-size` 的规范文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Sm => "sm",
            Self::Lg => "lg",
        }
    }
}

fn toggle_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/toggle flex w-fit shrink-0 items-center justify-center gap-1 whitespace-nowrap rounded-control border border-transparent text-sm font-medium outline-none transition-all hover:bg-muted hover:text-foreground aria-pressed:bg-muted data-[state=on]:bg-muted focus-visible:border-ring focus-visible:ring-focus focus-visible:ring-ring/50 aria-invalid:border-destructive aria-invalid:ring-focus aria-invalid:ring-destructive/20 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40 disabled:pointer-events-none disabled:opacity-50 aria-disabled:opacity-50 [&_icon]:pointer-events-none [&_icon]:shrink-0 [&_icon:not([class*='size-'])]:size-4 forced-colors:data-pressed:bg-[Highlight] forced-colors:data-pressed:text-[HighlightText]"
    )
}

fn toggle_variant_sheet(variant: ToggleVariant) -> &'static Sheet {
    match variant {
        ToggleVariant::Default => recipe!(
            root = ::zenui_runtime;
            "bg-transparent"
        ),
        ToggleVariant::Outline => recipe!(
            root = ::zenui_runtime;
            "border-input bg-transparent forced-colors:border-border"
        ),
    }
}

fn toggle_size_sheet(size: ToggleSize) -> &'static Sheet {
    match size {
        ToggleSize::Default => recipe!(
            root = ::zenui_runtime;
            "h-8 min-w-8 px-2.5 has-[>[data-icon=inline-end]]:pe-2 has-[>[data-icon=inline-start]]:ps-2"
        ),
        ToggleSize::Sm => recipe!(
            root = ::zenui_runtime;
            "h-7 min-w-7 rounded-[min(var(--radius-md),12px)] px-2.5 text-[0.8rem] has-[>[data-icon=inline-end]]:pe-1.5 has-[>[data-icon=inline-start]]:ps-1.5 [&_icon:not([class*='size-'])]:size-3.5"
        ),
        ToggleSize::Lg => recipe!(
            root = ::zenui_runtime;
            "h-9 min-w-9 px-2.5 has-[>[data-icon=inline-end]]:pe-2 has-[>[data-icon=inline-start]]:ps-2"
        ),
    }
}

/// 返回 `Toggle` 的三张有序编译期 nova 配方表 `[base, variant, size]`（`Origin::Components`）。
#[must_use]
pub fn toggle_variants(variant: ToggleVariant, size: ToggleSize) -> [&'static Sheet; 3] {
    [
        toggle_base_sheet(),
        toggle_variant_sheet(variant),
        toggle_size_sheet(size),
    ]
}

/// 返回携带 `data-slot="toggle"`、`data-variant`、`data-size` 与三张有序配方表的 [`PartContext`]。
#[must_use]
pub fn toggle_variants_part(variant: ToggleVariant, size: ToggleSize) -> PartContext {
    let [base, var_sheet, size_sheet] = toggle_variants(variant, size);
    PartContext::new()
        .attr(attr("data-slot", "toggle"))
        .attr(attr("data-variant", variant.as_str()))
        .attr(attr("data-size", size.as_str()))
        .sheet(base)
        .sheet(var_sheet)
        .sheet(size_sheet)
}

/// shadcn nova 皮肤的独立 `Toggle` 组件。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Toggle(
    #[optional] pressed: Option<ToggleValue>,
    #[optional] variant: ToggleVariant,
    #[optional] size: ToggleSize,
    #[optional] disabled: BoolProp,
    #[optional] focusable_when_disabled: BoolProp,
    #[optional] on_pressed_change: Option<BoolChange>,
    #[optional] controller: Option<ToggleController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = toggle_variants_part(variant, size).class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = skin.merge(base_part);
            view! { root = ::zenui_runtime; <button part={merged} /> }
        }),
    };
    view! {
        root = ::zenui_runtime;
        <UiToggle
            pressed={pressed}
            disabled={disabled}
            focusable_when_disabled={focusable_when_disabled}
            on_pressed_change={on_pressed_change}
            controller={controller}
            render={composed_render}
            children={children}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CapabilityMatrix, Compose, ComposeInput, Environment, Facts, ForcedColorsPref, Inherited,
        InlineDecl, LengthPercentage, NodeFacts, PointerEventsVal, PseudoStateFlags, Resolve,
        ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{ToggleSize, ToggleVariant, toggle_variants};

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn toggle_variants_compile_and_resolve_sizes_pressed_outline_and_hc() {
        let theme = Theme::light();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let muted = theme.color(ColorToken::Muted).expect("muted");
        let input_border = theme.color(ColorToken::Input).expect("input");

        for (size, exp_h) in [
            (ToggleSize::Sm, 28.0),
            (ToggleSize::Default, 32.0),
            (ToggleSize::Lg, 36.0),
        ] {
            for variant in ToggleVariant::ALL {
                let [b, v, s] = toggle_variants(variant, size);
                assert!(b.is_compiled() && v.is_compiled() && s.is_compiled());
                let set = Compose::run(
                    ComposeInput::new()
                        .with_recipe(b)
                        .with_recipe(v)
                        .with_recipe(s),
                )
                .unwrap();
                let mut facts = NodeFacts::new("button")
                    .with_attr("aria-pressed", "true")
                    .with_attr("data-pressed", "")
                    .with_attr("data-state", "on");
                facts = attach(attach(attach(facts, b), v), s);
                let style = Resolve::run_with_written(ResolveInput::new(
                    set,
                    &Facts::standalone(facts.clone()),
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                ))
                .expect("toggle")
                .style;
                assert_eq!(style.paint.background_color.0, muted);
                assert_eq!(style.layout.flex_shrink.to_f32(), 0.0);
                assert!(
                    (style.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05,
                    "{variant:?} must keep a 1px border box so focus/invalid/forced-colors borders never shift layout"
                );
                assert!(matches!(
                    style.layout.height,
                    SizeValue::Length(LengthPercentage::Px(px)) if (px.to_f64_px() - exp_h).abs() < 0.05
                ));
                if variant == ToggleVariant::Outline {
                    assert_eq!(style.paint.border_color.top.0, input_border);
                }

                let mut hc_env = env.clone();
                hc_env.forced_colors = ForcedColorsPref::Active;
                let hovered_facts = facts.with_states(PseudoStateFlags::HOVER);
                let hc_style = Resolve::run_with_written(ResolveInput::new(
                    set,
                    &Facts::standalone(hovered_facts.clone()),
                    &Inherited::root(&hc_env),
                    &hc_env,
                    ThemeGeneration::INITIAL,
                ))
                .expect("hc toggle")
                .style;
                assert_eq!(
                    hc_style.paint.background_color,
                    hc_env.system_colors.highlight
                );

                // 同时在 `forced-color-adjust: none` 下直检级联胜者：防止 Stage 7 的
                // `paired_background(HighlightText)` 掩盖变体表 `hover:bg-muted` 覆写基础表
                // `forced-colors:data-pressed:bg-[Highlight]` 的回归。
                let adjust_none = InlineDecl::parse_single_property(
                    "forced-color-adjust",
                    "none",
                    CapabilityMatrix::CURRENT,
                )
                .expect("parse forced-color-adjust");
                let hc_raw_winner = Resolve::run_with_extra_inline(
                    ResolveInput::new(
                        set,
                        &Facts::standalone(hovered_facts),
                        &Inherited::root(&hc_env),
                        &hc_env,
                        ThemeGeneration::INITIAL,
                    ),
                    &adjust_none,
                )
                .expect("hc raw cascade winner toggle")
                .style;
                assert_eq!(
                    hc_raw_winner.paint.background_color, hc_env.system_colors.highlight,
                    "{variant:?} hovered pressed toggle must win forced-colors:data-pressed:bg-[Highlight] in cascade without relying on paired_background"
                );
            }
        }

        // 软禁用（aria-disabled）保留指针事件以便 tooltip/悬停可发现，仅硬禁用（disabled）阻断指针。
        let [b, v, s] = toggle_variants(ToggleVariant::Default, ToggleSize::Default);
        let set = Compose::run(
            ComposeInput::new()
                .with_recipe(b)
                .with_recipe(v)
                .with_recipe(s),
        )
        .unwrap();
        let soft_facts = attach(
            attach(
                attach(
                    NodeFacts::new("button").with_attr("aria-disabled", "true"),
                    b,
                ),
                v,
            ),
            s,
        );
        let soft = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(soft_facts),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("soft disabled toggle")
        .style;
        assert_eq!(soft.props.pointer_events, PointerEventsVal::Auto);
        assert!((soft.paint.opacity.to_f64() - 0.5).abs() < 0.01);

        let hard_facts = attach(
            attach(
                attach(
                    NodeFacts::new("button").with_states(PseudoStateFlags::DISABLED),
                    b,
                ),
                v,
            ),
            s,
        );
        let hard = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(hard_facts),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hard disabled toggle")
        .style;
        assert_eq!(hard.props.pointer_events, PointerEventsVal::None);
        assert!((hard.paint.opacity.to_f64() - 0.5).abs() < 0.01);
    }
}
