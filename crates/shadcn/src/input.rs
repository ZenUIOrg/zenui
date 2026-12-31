//! shadcn `--base ui-sdk`（nova 风格）的 `Input` 皮肤组件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/input.tsx` 与 `style-nova.css`（`.cn-input`）：
//! - 全部值绑定、可取消 `on_value_change`、`on_submit`、`password`、`max_length` 与命令式
//!   [`InputController`](zenui_ui::InputController) 行为委托给无样式 [`zenui_ui::Input`]；
//! - 显式声明 `grow-0 min-w-0` 覆写 `<text-input>` 内建默认 `flex-grow: 1; min-width: 80px`，
//!   避免在 `flex-col` 字段容器内异常拉伸或在窄容器内溢出；
//! - 高对比度（`forced-colors: active`）显式映射至系统 `Field` / `FieldText` 颜色对。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolProp, Input as UiInput, InputController, InputSubmit, InputValue, StringChange,
};
use zenui_view::{ClassInput, PartContext, PartRenderer, attr};

/// `Input` 单行文本输入的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn input_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "grow-0 w-full min-w-0 h-8 rounded-control border border-input bg-transparent dark:bg-input/30 px-2.5 py-1 text-base md:text-sm text-foreground outline-none transition-colors selection:bg-primary selection:text-primary-foreground placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-focus focus-visible:ring-ring/50 aria-invalid:border-destructive dark:aria-invalid:border-destructive/50 aria-invalid:ring-focus aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-50 disabled:bg-input/50 dark:disabled:bg-input/80 forced-colors:border-border forced-colors:bg-[Field] forced-colors:text-[FieldText] forced-colors:selection:bg-[Highlight] forced-colors:selection:text-[HighlightText]"
    )
}

/// shadcn nova 皮肤的 `Input` 单行文本输入组件。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Input(
    #[optional] value: InputValue,
    #[optional] placeholder: Option<Read<String>>,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] invalid: BoolProp,
    #[optional] password: BoolProp,
    #[optional] max_length: Option<usize>,
    #[optional] on_value_change: Option<StringChange>,
    #[optional] on_submit: Option<InputSubmit>,
    #[optional] controller: Option<InputController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "input"))
        .sheet(input_recipe())
        .class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = skin.merge(base_part);
            view! { root = ::zenui_runtime; <text-input part={merged} /> }
        }),
    };

    view! {
        root = ::zenui_runtime;
        <UiInput
            value={value}
            placeholder={placeholder}
            disabled={disabled}
            read_only={read_only}
            required={required}
            invalid={invalid}
            password={password}
            max_length={max_length}
            on_value_change={on_value_change}
            on_submit={on_submit}
            controller={controller}
            render={composed_render}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CapabilityMatrix, ColorSchemePref, Compose, ComposeInput, CursorVal, Environment, Facts,
        ForcedColorsPref, Inherited, InlineDecl, LengthPercentage, NodeFacts, PointerEventsVal,
        PseudoStateFlags, Resolve, ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::input_recipe;

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px SizeValue, got {other:?}"),
        }
    }

    #[test]
    fn input_recipe_compiles_and_resolves_metrics_states_dark_and_forced_colors() {
        assert!(input_recipe().is_compiled());
        let set = Compose::run(ComposeInput::new().with_recipe(input_recipe())).unwrap();

        let light_theme = Theme::light();
        let light_env = themed_env(light_theme.clone());
        let ring = light_theme.color(ColorToken::Ring).expect("ring");
        let destructive = light_theme
            .color(ColorToken::Destructive)
            .expect("destructive");

        let idle = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input").with_attr("data-slot", "input"),
                input_recipe(),
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("idle input")
        .style;
        assert!((size_px(idle.layout.height) - 32.0).abs() < 0.05);
        assert!((idle.layout.flex_grow.to_f64() - 0.0).abs() < 1e-4);
        assert!((size_px(idle.layout.min_width) - 0.0).abs() < 0.05);
        assert!(idle.paint.box_shadow.as_deref().unwrap_or(&[]).is_empty());

        let focused = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input")
                    .with_attr("data-slot", "input")
                    .with_states(PseudoStateFlags::FOCUS_VISIBLE),
                input_recipe(),
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("focused input")
        .style;
        assert_eq!(focused.paint.border_color.top.0, ring);
        assert!(
            !focused
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "focus-visible input must emit 3px ring"
        );

        let invalid = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input")
                    .with_attr("data-slot", "input")
                    .with_attr("aria-invalid", "true"),
                input_recipe(),
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("invalid input")
        .style;
        assert_eq!(invalid.paint.border_color.top.0, destructive);
        assert!(
            !invalid
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty()
        );

        let disabled = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input")
                    .with_attr("data-slot", "input")
                    .with_states(PseudoStateFlags::DISABLED),
                input_recipe(),
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("disabled input")
        .style;
        assert!((disabled.paint.opacity.to_f64() - 0.5).abs() < 0.01);
        assert_eq!(disabled.props.pointer_events, PointerEventsVal::None);
        assert_eq!(disabled.props.cursor, CursorVal::NotAllowed);
        assert_ne!(disabled.paint.background_color, idle.paint.background_color);

        let mut dark_env = themed_env(Theme::dark());
        dark_env.color_scheme = ColorSchemePref::Dark;
        let dark_idle = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input").with_attr("data-slot", "input"),
                input_recipe(),
            )),
            &Inherited::root(&dark_env),
            &dark_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("dark idle input")
        .style;
        assert_ne!(
            dark_idle.paint.background_color, idle.paint.background_color,
            "dark input must resolve dark:bg-input/30"
        );

        let mut hc_env = light_env.clone();
        hc_env.forced_colors = ForcedColorsPref::Active;
        let fca_none = InlineDecl::parse_single_property(
            "forced-color-adjust",
            "none",
            CapabilityMatrix::CURRENT,
        )
        .expect("inline decl");
        let hc_style = Resolve::run_with_extra_inline(
            ResolveInput::new(
                set,
                &Facts::standalone(attach(
                    NodeFacts::new("text-input").with_attr("data-slot", "input"),
                    input_recipe(),
                )),
                &Inherited::root(&hc_env),
                &hc_env,
                ThemeGeneration::INITIAL,
            ),
            &fca_none,
        )
        .expect("hc input")
        .style;
        assert_eq!(hc_style.paint.background_color, hc_env.system_colors.field);
        assert_eq!(hc_style.text.color, hc_env.system_colors.field_text);

        // Caller Utility class overrides Components h-8.
        let caller: &'static Sheet = zenui_macro::recipe!(root = ::zenui_runtime; "h-10");
        let caller_set = Compose::run(
            ComposeInput::new()
                .with_recipe(input_recipe())
                .with_caller(caller),
        )
        .unwrap();
        let overridden = Resolve::run_with_written(ResolveInput::new(
            caller_set,
            &Facts::standalone(attach(
                attach(
                    NodeFacts::new("text-input").with_attr("data-slot", "input"),
                    input_recipe(),
                ),
                caller,
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("caller override")
        .style;
        assert!((size_px(overridden.layout.height) - 40.0).abs() < 0.05);
    }
}
