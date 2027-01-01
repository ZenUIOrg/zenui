//! shadcn `--base ui-sdk`（nova 风格）的 `Button` 皮肤部件与三层有序配方表。
//!
//! 皮肤配方严格对齐 shadcn `style-nova.css`（`.cn-button`、6 种变体、8 种尺寸）：
//! - **三张有序编译期配方表（`Origin::Components`）**：`[base, variant, size]` 依次叠加，
//!   保证 `size-*` 图标按钮正方形尺寸稳定覆写基础 `w-fit`，且任意调用方 `class`
//!   （`Origin::Utilities`）天然覆写三张配方表而无需手写 `!important`。
//! - **原生逻辑光学留白**：使用直接子代 `has-[>[data-icon=inline-start]]:ps-*` 与
//!   `has-[>[data-icon=inline-end]]:pe-*`，在 LTR 下与 nova `pl-*`/`pr-*` 像素一致，
//!   在 RTL 下自动镜像。
//! - **软禁用视觉语义**：叠加 `aria-disabled:opacity-50`（不附带 `pointer-events-none`），
//!   让 `focusable_when_disabled` 与 `pending` 按钮保持可聚焦、可悬停显示 tooltip 并维持
//!   `not-allowed` 光标，同时呈现一致的不可操作视觉降权。
//! - **纯行为委托**：所有焦点、键盘（Enter / Space 抬起激活）、表单提交、禁用门控、
//!   `pending` 1 秒延迟读屏播报与多态 `render` 检测全部委托给无样式 [`zenui_ui::Button`]。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{BoolProp, Button as UiButton, ButtonType};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// shadcn `Button` 的 6 种视觉变体（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ButtonVariant {
    /// 主按钮：强调色底与反色文字（默认）。
    #[default]
    Default,
    /// 描边按钮：细边框、表面底色，暗色模式使用半透明 input 表面。
    Outline,
    /// 次按钮：柔和次级底色，悬停经 `color-mix(in oklch, ...)` 混合 5% 前景色。
    Secondary,
    /// 幽灵按钮：静默无底无边框，悬停与展开态显示柔和底色。
    Ghost,
    /// 破坏性按钮：低不透明度危险色调底与危险色文字/焦点环。
    Destructive,
    /// 链接外观按钮：强调色文字，悬停下划线并偏移 4px。
    Link,
}

impl ButtonVariant {
    /// 全部 6 种变体（固定顺序，供测试与 gallery 矩阵遍历）。
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::Outline,
        Self::Secondary,
        Self::Ghost,
        Self::Destructive,
        Self::Link,
    ];

    /// 写入 `data-variant` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Outline => "outline",
            Self::Secondary => "secondary",
            Self::Ghost => "ghost",
            Self::Destructive => "destructive",
            Self::Link => "link",
        }
    }
}

/// shadcn `Button` 的 8 种尺寸（4 种文本按钮 + 4 种正方形图标按钮，镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ButtonSize {
    /// 默认文本按钮（32px 高、`px-2.5`）。
    #[default]
    Default,
    /// 超小文本按钮（24px 高、`text-xs`、图标 12px）。
    Xs,
    /// 小文本按钮（28px 高、`text-[0.8rem]`、图标 14px）。
    Sm,
    /// 大文本按钮（36px 高、`px-2.5`）。
    Lg,
    /// 默认正方形图标按钮（32×32）。
    Icon,
    /// 超小正方形图标按钮（24×24、图标 12px）。
    IconXs,
    /// 小正方形图标按钮（28×28）。
    IconSm,
    /// 大正方形图标按钮（36×36）。
    IconLg,
}

impl ButtonSize {
    /// 全部 8 种尺寸（固定顺序，供测试与 gallery 矩阵遍历）。
    pub const ALL: [Self; 8] = [
        Self::Default,
        Self::Xs,
        Self::Sm,
        Self::Lg,
        Self::Icon,
        Self::IconXs,
        Self::IconSm,
        Self::IconLg,
    ];

    /// 写入 `data-size` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Xs => "xs",
            Self::Sm => "sm",
            Self::Lg => "lg",
            Self::Icon => "icon",
            Self::IconXs => "icon-xs",
            Self::IconSm => "icon-sm",
            Self::IconLg => "icon-lg",
        }
    }
}

#[inline]
fn button_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/button flex w-fit shrink-0 items-center justify-center whitespace-nowrap transition-all outline-none select-none disabled:pointer-events-none disabled:opacity-50 aria-disabled:opacity-50 [&_icon]:pointer-events-none [&_icon]:shrink-0 focus-visible:border-ring focus-visible:ring-ring/50 aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 aria-invalid:border-destructive dark:aria-invalid:border-destructive/50 rounded-control border border-transparent bg-clip-padding text-sm font-medium focus-visible:ring-focus aria-invalid:ring-focus active:not-aria-[haspopup]:translate-y-px [&_icon:not([class*='size-'])]:size-4"
    )
}

#[inline]
fn button_variant_sheet(variant: ButtonVariant) -> &'static Sheet {
    match variant {
        ButtonVariant::Default => recipe!(
            root = ::zenui_runtime;
            "bg-primary text-primary-foreground hover:bg-primary/80"
        ),
        ButtonVariant::Outline => recipe!(
            root = ::zenui_runtime;
            "border-border bg-background hover:bg-muted hover:text-foreground dark:bg-input/30 dark:border-input dark:hover:bg-input/50 aria-expanded:bg-muted aria-expanded:text-foreground"
        ),
        ButtonVariant::Secondary => recipe!(
            root = ::zenui_runtime;
            "bg-secondary text-secondary-foreground hover:bg-[color-mix(in_oklch,var(--secondary),var(--foreground)_5%)] aria-expanded:bg-secondary aria-expanded:text-secondary-foreground"
        ),
        ButtonVariant::Ghost => recipe!(
            root = ::zenui_runtime;
            "hover:bg-muted hover:text-foreground dark:hover:bg-muted/50 aria-expanded:bg-muted aria-expanded:text-foreground"
        ),
        ButtonVariant::Destructive => recipe!(
            root = ::zenui_runtime;
            "bg-destructive/10 hover:bg-destructive/20 focus-visible:ring-destructive/20 dark:focus-visible:ring-destructive/40 dark:bg-destructive/20 text-destructive focus-visible:border-destructive/40 dark:hover:bg-destructive/30"
        ),
        ButtonVariant::Link => recipe!(
            root = ::zenui_runtime;
            "text-primary underline-offset-4 hover:underline"
        ),
    }
}

#[inline]
fn button_size_sheet(size: ButtonSize) -> &'static Sheet {
    match size {
        ButtonSize::Default => recipe!(
            root = ::zenui_runtime;
            "h-8 gap-1.5 px-2.5 has-[>[data-icon=inline-end]]:pe-2 has-[>[data-icon=inline-start]]:ps-2"
        ),
        ButtonSize::Xs => recipe!(
            root = ::zenui_runtime;
            "h-6 gap-1 rounded-[min(var(--radius-md),10px)] px-2 text-xs in-data-[slot=button-group]:rounded-control has-[>[data-icon=inline-end]]:pe-1.5 has-[>[data-icon=inline-start]]:ps-1.5 [&_icon:not([class*='size-'])]:size-3"
        ),
        ButtonSize::Sm => recipe!(
            root = ::zenui_runtime;
            "h-7 gap-1 rounded-[min(var(--radius-md),12px)] px-2.5 text-[0.8rem] in-data-[slot=button-group]:rounded-control has-[>[data-icon=inline-end]]:pe-1.5 has-[>[data-icon=inline-start]]:ps-1.5 [&_icon:not([class*='size-'])]:size-3.5"
        ),
        ButtonSize::Lg => recipe!(
            root = ::zenui_runtime;
            "h-9 gap-1.5 px-2.5 has-[>[data-icon=inline-end]]:pe-2 has-[>[data-icon=inline-start]]:ps-2"
        ),
        ButtonSize::Icon => recipe!(
            root = ::zenui_runtime;
            "size-8"
        ),
        ButtonSize::IconXs => recipe!(
            root = ::zenui_runtime;
            "size-6 rounded-[min(var(--radius-md),10px)] in-data-[slot=button-group]:rounded-control [&_icon:not([class*='size-'])]:size-3"
        ),
        ButtonSize::IconSm => recipe!(
            root = ::zenui_runtime;
            "size-7 rounded-[min(var(--radius-md),12px)] in-data-[slot=button-group]:rounded-control"
        ),
        ButtonSize::IconLg => recipe!(
            root = ::zenui_runtime;
            "size-9"
        ),
    }
}

/// 返回 `Button` 的三张有序编译期 nova 配方表 `[base, variant, size]`（全部落入 `Origin::Components`）。
///
/// 供跨组件复用（例如将按钮视觉施加到链接、分页项、对话框动作或日历格等任意元素）。
#[inline]
#[must_use]
pub fn button_variants(variant: ButtonVariant, size: ButtonSize) -> [&'static Sheet; 3] {
    [
        button_base_sheet(),
        button_variant_sheet(variant),
        button_size_sheet(size),
    ]
}

/// 返回携带 `data-slot="button"`、`data-variant`、`data-size` 与三张有序配方表的 [`PartContext`]。
///
/// 可直接传给任意元素（如 `<text role="link" part={button_variants_part(ButtonVariant::Outline, ButtonSize::Sm)} />`）
/// 或通过 `PartContext::merge` 与其它原语部件组合。
#[inline]
#[must_use]
pub fn button_variants_part(variant: ButtonVariant, size: ButtonSize) -> PartContext {
    let [base, var_sheet, size_sheet] = button_variants(variant, size);
    PartContext::new()
        .attr(attr("data-slot", "button"))
        .attr(attr("data-variant", variant.as_str()))
        .attr(attr("data-size", size.as_str()))
        .sheet(base)
        .sheet(var_sheet)
        .sheet(size_sheet)
}

/// shadcn nova 皮肤的 `Button` 组件。
///
/// 组合 [`button_variants_part`] 皮肤与无样式 [`zenui_ui::Button`] 原语：
/// 支持 6 种变体、8 种尺寸、调用方 `class`（`Origin::Utilities` 覆写）、`disabled`、
/// `focusable_when_disabled`、`pending` / `pending_announcement`、`button_type`、
/// 多态 `render` 以及 `view!` 一等组件属性透传（`aria:*`、`data:*`、`on:*`、`style`/`style:*`、
/// `ref`、`tab-index`、`access-key` 等）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn Button(
    #[optional] variant: ButtonVariant,
    #[optional] size: ButtonSize,
    #[optional] class: ClassInput,
    #[optional] disabled: BoolProp,
    #[optional] focusable_when_disabled: BoolProp,
    #[optional] pending: BoolProp,
    #[optional] pending_announcement: Option<String>,
    #[optional] button_type: ButtonType,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = button_variants_part(variant, size).class_input(class);
    match render {
        Some(user_render) => {
            let composed_render = PartRenderer::from(move |base_part: PartContext| {
                user_render.render(skin.merge(base_part))
            });
            view! {
                root = ::zenui_runtime;
                <UiButton
                    disabled={disabled}
                    focusable_when_disabled={focusable_when_disabled}
                    pending={pending}
                    pending_announcement={pending_announcement}
                    button_type={button_type}
                    render={composed_render}
                    children={children}
                />
            }
        }
        // 默认原生 `<button>` 路径零 `PartRenderer` 堆装箱：先挂载无样式原语再把皮肤作为默认上下文叠加到根计划。
        None => {
            let plan: MountResult<MountPlan> = view! {
                root = ::zenui_runtime;
                <UiButton
                    disabled={disabled}
                    focusable_when_disabled={focusable_when_disabled}
                    pending={pending}
                    pending_announcement={pending_announcement}
                    button_type={button_type}
                    children={children}
                />
            };
            skin.apply_to_plan(plan?)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CascadeDirection, ColorSchemePref, Compose, ComposeInput, ElementTree, Environment, Facts,
        FixedPercent, ForcedColorsPref, Inherited, LengthPercentage, NodeFacts, PointerEventsVal,
        PseudoStateFlags, Resolve, ResolveInput, Sheet, SizeValue, TextDecorationLineFlags,
        ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use super::{ButtonSize, ButtonVariant, button_variants};

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn resolve_button(
        variant: ButtonVariant,
        size: ButtonSize,
        facts_fn: impl FnOnce(NodeFacts) -> NodeFacts,
        env: &Environment,
    ) -> zenui_style::cascade::ComputedStyle {
        let sheets = button_variants(variant, size);
        let mut compose = ComposeInput::new();
        let mut facts = NodeFacts::new("button")
            .with_attr("data-slot", "button")
            .with_attr("data-variant", variant.as_str())
            .with_attr("data-size", size.as_str());
        for sheet in sheets {
            compose = compose.with_recipe(sheet);
            for &tok in sheet.tokens().unwrap_or(&[]) {
                facts = facts.with_class(tok);
            }
        }
        facts = facts_fn(facts);
        let set = Compose::run(compose).expect("compose button sheets");
        let facts = Facts::standalone(facts);
        let inherited = Inherited::root(env);
        Resolve::run_with_written(ResolveInput::new(
            set,
            &facts,
            &inherited,
            env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve button sheets")
        .style
    }

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px SizeValue, got {other:?}"),
        }
    }

    fn pad_px(value: LengthPercentage) -> f64 {
        match value {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px LengthPercentage, got {other:?}"),
        }
    }

    #[test]
    fn all_48_variant_size_combinations_compile_and_resolve_with_exact_nova_metrics() {
        let light = themed_env(Theme::light());
        let mut dark = themed_env(Theme::dark());
        dark.color_scheme = ColorSchemePref::Dark;
        let mut high_contrast = themed_env(Theme::light());
        high_contrast.forced_colors = ForcedColorsPref::Active;

        let expected_heights = [
            (ButtonSize::Xs, 24.0, false),
            (ButtonSize::Sm, 28.0, false),
            (ButtonSize::Default, 32.0, false),
            (ButtonSize::Lg, 36.0, false),
            (ButtonSize::IconXs, 24.0, true),
            (ButtonSize::IconSm, 28.0, true),
            (ButtonSize::Icon, 32.0, true),
            (ButtonSize::IconLg, 36.0, true),
        ];

        for variant in ButtonVariant::ALL {
            for (size, expected_h, is_square_icon) in expected_heights {
                let sheets = button_variants(variant, size);
                for sheet in sheets {
                    assert!(
                        sheet.is_compiled(),
                        "{variant:?}/{size:?} sheet must compile"
                    );
                }
                for env in [&light, &dark, &high_contrast] {
                    let style = resolve_button(variant, size, |f| f, env);
                    assert!(
                        (size_px(style.layout.height) - expected_h).abs() < 0.01,
                        "{variant:?}/{size:?} height mismatch"
                    );
                    if is_square_icon {
                        assert!(
                            (size_px(style.layout.width) - expected_h).abs() < 0.01,
                            "{variant:?}/{size:?} square icon width must override w-fit"
                        );
                    } else {
                        assert!(
                            matches!(style.layout.width, SizeValue::FitContent),
                            "{variant:?}/{size:?} text button must keep fit-content width"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn caller_utility_sheet_overrides_components_recipe_and_state_variants_resolve() {
        let env = themed_env(Theme::light());

        // 1. aria-disabled 与 disabled 视觉降权到 0.5，且 aria-disabled 不写 pointer-events: none。
        let aria_disabled = resolve_button(
            ButtonVariant::Default,
            ButtonSize::Default,
            |f| f.with_attr("aria-disabled", "true"),
            &env,
        );
        assert!((aria_disabled.paint.opacity.to_f64() - 0.5).abs() < 0.01);
        assert_ne!(
            aria_disabled.props.pointer_events,
            PointerEventsVal::None,
            "aria-disabled must keep pointer events for tooltip hover"
        );

        let hard_disabled = resolve_button(
            ButtonVariant::Default,
            ButtonSize::Default,
            |f| f.with_states(PseudoStateFlags::DISABLED),
            &env,
        );
        assert!((hard_disabled.paint.opacity.to_f64() - 0.5).abs() < 0.01);
        assert_eq!(hard_disabled.props.pointer_events, PointerEventsVal::None);

        // 2. active:not-aria-[haspopup]:translate-y-px：普通按钮按压下移 1px，带 aria-haspopup 时抑制。
        let pressed_plain = resolve_button(
            ButtonVariant::Default,
            ButtonSize::Default,
            |f| f.with_states(PseudoStateFlags::ACTIVE),
            &env,
        );
        assert!(
            pressed_plain
                .effects
                .as_ref()
                .and_then(|e| e.translate)
                .is_some(),
            "plain active button must apply translate-y-px"
        );
        let pressed_popup_trigger = resolve_button(
            ButtonVariant::Default,
            ButtonSize::Default,
            |f| {
                f.with_states(PseudoStateFlags::ACTIVE)
                    .with_attr("aria-haspopup", "menu")
            },
            &env,
        );
        assert!(
            pressed_popup_trigger
                .effects
                .as_ref()
                .and_then(|e| e.translate)
                .is_none(),
            "active button with aria-haspopup must suppress translate-y-px"
        );

        // 3. focus-visible 与 aria-invalid 分别产生 3px ring（box-shadow）。
        let focused = resolve_button(
            ButtonVariant::Default,
            ButtonSize::Default,
            |f| f.with_states(PseudoStateFlags::FOCUS_VISIBLE),
            &env,
        );
        assert!(
            !focused
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "focus-visible must emit 3px ring"
        );
        let invalid = resolve_button(
            ButtonVariant::Outline,
            ButtonSize::Default,
            |f| f.with_attr("aria-invalid", "true"),
            &env,
        );
        assert!(
            !invalid
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "aria-invalid must emit 3px destructive ring"
        );

        // 4. Secondary hover 经 color-mix(in oklch, ...) 混合，Link hover 下划线且 offset=4px。
        let sec_rest = resolve_button(ButtonVariant::Secondary, ButtonSize::Default, |f| f, &env);
        let sec_hover = resolve_button(
            ButtonVariant::Secondary,
            ButtonSize::Default,
            |f| f.with_states(PseudoStateFlags::HOVER),
            &env,
        );
        assert_ne!(
            sec_rest.paint.background_color, sec_hover.paint.background_color,
            "secondary hover must resolve color-mix(in oklch, ...) to a distinct background"
        );
        let link_hover = resolve_button(
            ButtonVariant::Link,
            ButtonSize::Default,
            |f| f.with_states(PseudoStateFlags::HOVER),
            &env,
        );
        assert!(
            link_hover.text.text_decoration_line == TextDecorationLineFlags::UNDERLINE,
            "link hover must apply underline"
        );

        // 5. Caller Origin::Utilities class 覆盖三张配方表中的宽度与高度。
        let caller: &'static Sheet = zenui_macro::recipe!(root = ::zenui_runtime; "w-full h-12");
        let [base, var, size] = button_variants(ButtonVariant::Default, ButtonSize::Default);
        let compose = ComposeInput::new()
            .with_recipe(base)
            .with_recipe(var)
            .with_recipe(size)
            .with_caller(caller);
        let mut facts = NodeFacts::new("button");
        for sheet in [base, var, size, caller] {
            for &tok in sheet.tokens().unwrap_or(&[]) {
                facts = facts.with_class(tok);
            }
        }
        let set = Compose::run(compose).expect("compose with caller");
        let resolved = Resolve::run_with_written(ResolveInput::new(
            set,
            &Facts::standalone(facts),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve with caller")
        .style;
        assert!(
            (size_px(resolved.layout.height) - 48.0).abs() < 0.01,
            "caller Utility h-12 must beat Components h-8"
        );
        assert!(
            matches!(
                resolved.layout.width,
                SizeValue::Length(LengthPercentage::Percent(p)) if p == FixedPercent::HUNDRED
            ),
            "caller Utility w-full must beat Components w-fit"
        );
    }

    #[test]
    fn logical_icon_padding_flips_cleanly_between_ltr_and_rtl_and_button_group_overrides_radius() {
        let [base, var, size] = button_variants(ButtonVariant::Default, ButtonSize::Default);
        let compose = ComposeInput::new()
            .with_recipe(base)
            .with_recipe(var)
            .with_recipe(size);
        let set = Compose::run(compose).expect("compose");

        for (dir, expected_left, expected_right) in [
            (CascadeDirection::Ltr, 8.0, 10.0),
            (CascadeDirection::Rtl, 10.0, 8.0),
        ] {
            let mut env = themed_env(Theme::light());
            env.direction = dir;
            let mut btn = NodeFacts::new("button");
            btn.direction = Some(dir);
            for sheet in [base, var, size] {
                for &tok in sheet.tokens().unwrap_or(&[]) {
                    btn = btn.with_class(tok);
                }
            }
            let icon = NodeFacts::new("icon").with_attr("data-icon", "inline-start");
            let mut tree = ElementTree::new();
            let root_id = tree
                .add_node(None, NodeFacts::new("view"))
                .expect("add root");
            let btn_id = tree.add_node(Some(root_id), btn).expect("add btn");
            tree.add_node(Some(btn_id), icon).expect("add icon");
            let facts = Facts::in_tree(Arc::new(tree), btn_id);
            let style = Resolve::run_with_written(ResolveInput::new(
                set,
                &facts,
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve icon padding")
            .style;
            assert!(
                (pad_px(style.layout.padding.left) - expected_left).abs() < 0.01,
                "{dir:?} left padding mismatch: got left={} right={}, expected ({expected_left}, {expected_right})",
                pad_px(style.layout.padding.left),
                pad_px(style.layout.padding.right),
            );
            assert!(
                (pad_px(style.layout.padding.right) - expected_right).abs() < 0.01,
                "{dir:?} right padding mismatch: got left={} right={}, expected ({expected_left}, {expected_right})",
                pad_px(style.layout.padding.left),
                pad_px(style.layout.padding.right),
            );
        }

        // in-data-[slot=button-group]:rounded-control 覆写 ButtonSize::Xs 的小圆角。
        let [xs_base, xs_var, xs_size] = button_variants(ButtonVariant::Outline, ButtonSize::Xs);
        let xs_set = Compose::run(
            ComposeInput::new()
                .with_recipe(xs_base)
                .with_recipe(xs_var)
                .with_recipe(xs_size),
        )
        .expect("compose xs");
        let env = themed_env(Theme::light());
        let make_xs_btn = || {
            let mut btn = NodeFacts::new("button");
            for sheet in [xs_base, xs_var, xs_size] {
                for &tok in sheet.tokens().unwrap_or(&[]) {
                    btn = btn.with_class(tok);
                }
            }
            btn
        };
        let standalone = Resolve::run_with_written(ResolveInput::new(
            xs_set,
            &Facts::standalone(make_xs_btn()),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("standalone xs")
        .style;
        let mut group_tree = ElementTree::new();
        let group_id = group_tree
            .add_node(
                None,
                NodeFacts::new("view").with_attr("data-slot", "button-group"),
            )
            .expect("add group");
        let child_id = group_tree
            .add_node(Some(group_id), make_xs_btn())
            .expect("add child");
        let grouped = Resolve::run_with_written(ResolveInput::new(
            xs_set,
            &Facts::in_tree(Arc::new(group_tree), child_id),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("grouped xs")
        .style;
        assert_ne!(
            standalone.paint.border_radius, grouped.paint.border_radius,
            "in-data-[slot=button-group]:rounded-control must override ButtonSize::Xs radius"
        );
    }
}
