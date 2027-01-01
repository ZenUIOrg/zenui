//! shadcn `--base ui-sdk`（nova 风格）的 `Textarea` 多行文本域皮肤组件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/textarea.tsx` 与 `style-nova.css`（`.cn-textarea`）：
//! - 委托无样式 [`zenui_ui::Input`]（`multiline = true`），自动获得多行换行、内部垂直滚动、
//!   `rows` 高度推导与 UIA `ScrollPattern` / `TextPattern`；
//! - 采用 `min-h-16`（64px）而不写死固定 `h-*`，保留 `rows` 自动撑高与内部滚动，同时以
//!   `grow-0 min-w-0` 防止 `<text-input>` 内建 `flex-grow: 1` 在纵向容器内意外拉伸。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolProp, Input as UiInput, InputController, InputSubmit, InputValue, StringChange,
    TextareaSubmitShortcut,
};
use zenui_view::{ClassInput, PartContext, PartRenderer, Read, attr};

/// `Textarea` 多行文本域的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn textarea_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex grow-0 min-h-16 w-full min-w-0 rounded-control border border-input bg-transparent dark:bg-input/30 px-2.5 py-2 text-base md:text-sm text-foreground outline-none transition-colors selection:bg-primary selection:text-primary-foreground placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-focus focus-visible:ring-ring/50 aria-invalid:border-destructive dark:aria-invalid:border-destructive/50 aria-invalid:ring-focus aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 disabled:cursor-not-allowed disabled:opacity-50 disabled:bg-input/50 dark:disabled:bg-input/80 forced-colors:border-border forced-colors:bg-[Field] forced-colors:text-[FieldText] forced-colors:selection:bg-[Highlight] forced-colors:selection:text-[HighlightText]"
    )
}

/// shadcn nova 皮肤的 `Textarea` 多行文本域组件。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Textarea(
    #[optional] value: InputValue,
    #[optional] placeholder: Option<Read<String>>,
    #[optional] rows: Option<u16>,
    #[optional] disabled: BoolProp,
    #[optional] read_only: BoolProp,
    #[optional] required: BoolProp,
    #[optional] invalid: BoolProp,
    #[optional] max_length: Option<usize>,
    #[optional] submit_shortcut: TextareaSubmitShortcut,
    #[optional] on_value_change: Option<StringChange>,
    #[optional] on_submit: Option<InputSubmit>,
    #[optional] controller: Option<InputController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "textarea"))
        .sheet(textarea_recipe())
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
            multiline={true}
            rows={rows}
            disabled={disabled}
            read_only={read_only}
            required={required}
            invalid={invalid}
            max_length={max_length}
            submit_shortcut={submit_shortcut}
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
        ForcedColorsPref, Inherited, InlineDecl, LengthPercentage, NodeFacts, PseudoStateFlags,
        Resolve, ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::textarea_recipe;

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
    fn textarea_recipe_compiles_and_preserves_auto_height_min_h_16_and_states() {
        assert!(textarea_recipe().is_compiled());
        let set = Compose::run(ComposeInput::new().with_recipe(textarea_recipe())).unwrap();

        let light_theme = Theme::light();
        let light_env = themed_env(light_theme.clone());
        let destructive = light_theme
            .color(ColorToken::Destructive)
            .expect("destructive");

        let idle = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input")
                    .with_attr("multiline", "")
                    .with_attr("data-slot", "textarea"),
                textarea_recipe(),
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("idle textarea")
        .style;
        assert!(
            matches!(idle.layout.height, SizeValue::Auto),
            "Textarea must keep height: auto so rows auto-sizing works"
        );
        assert!((size_px(idle.layout.min_height) - 64.0).abs() < 0.05);
        assert!((idle.layout.flex_grow.to_f64() - 0.0).abs() < 1e-4);

        let invalid = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input")
                    .with_attr("multiline", "")
                    .with_attr("aria-invalid", "true"),
                textarea_recipe(),
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("invalid textarea")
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
                    .with_attr("multiline", "")
                    .with_states(PseudoStateFlags::DISABLED),
                textarea_recipe(),
            )),
            &Inherited::root(&light_env),
            &light_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("disabled textarea")
        .style;
        assert!((disabled.paint.opacity.to_f64() - 0.5).abs() < 0.01);
        assert_eq!(disabled.props.cursor, CursorVal::NotAllowed);

        let mut dark_env = themed_env(Theme::dark());
        dark_env.color_scheme = ColorSchemePref::Dark;
        let dark_idle = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(attach(
                NodeFacts::new("text-input").with_attr("multiline", ""),
                textarea_recipe(),
            )),
            &Inherited::root(&dark_env),
            &dark_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("dark textarea")
        .style;
        assert_ne!(
            dark_idle.paint.background_color,
            idle.paint.background_color
        );

        let mut hc_env = light_env;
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
                    NodeFacts::new("text-input").with_attr("multiline", ""),
                    textarea_recipe(),
                )),
                &Inherited::root(&hc_env),
                &hc_env,
                ThemeGeneration::INITIAL,
            ),
            &fca_none,
        )
        .expect("hc textarea")
        .style;
        assert_eq!(hc_style.paint.background_color, hc_env.system_colors.field);
        assert_eq!(hc_style.text.color, hc_env.system_colors.field_text);
    }
}
