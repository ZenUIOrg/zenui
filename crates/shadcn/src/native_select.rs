//! shadcn `--base ui-sdk`（nova 风格）的 `NativeSelect` 下拉选择皮肤组件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/native-select.tsx` 与 `style-nova.css`（`.cn-native-select*`）：
//! - 全部 APG Select-Only Combobox 交互、锚定弹层、roving 导航、首字键入与 Windows UIA
//!   （`ComboBox` / `ExpandCollapse` / `Value` / `Selection` / `SelectionItem`）委托给无样式
//!   [`zenui_ui::NativeSelect`]、[`zenui_ui::NativeSelectOption`] 与 [`zenui_ui::NativeSelectOptGroup`]；
//! - 本模块提供 `NativeSelectSize`（`Default` 32px / `Sm` 28px）、7 份编译期 nova 配方表、
//!   逻辑内边距与尾部 `chevron-down` 图标（LTR/RTL 自动镜像），以及浅色/暗色/高对比度配色；
//! - 规范行为类型（`NativeSelectContext`、`NativeSelectContextBuilder`、`NativeSelectController`、
//!   `NativeSelectValue`、`NativeSelectOpen`、`NativeSelectOpenChange`）仅由 `zenui::ui` 导出（ADR-0068）。

use zenui_macro::{component, recipe, view};
use zenui_runtime::{ElementRef, memo, once};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolProp, NativeSelect as UiNativeSelect, NativeSelectContext, NativeSelectController,
    NativeSelectOptGroup as UiNativeSelectOptGroup, NativeSelectOption as UiNativeSelectOption,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, Read, attr};

/// `NativeSelect` 的高度档位（镜像 `data-size="default" | "sm"`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NativeSelectSize {
    /// 标准高度（`h-8` / 32px，默认）。
    #[default]
    Default,
    /// 紧凑高度（`h-7` / 28px）。
    Sm,
}

impl NativeSelectSize {
    /// 全部 2 种尺寸档位。
    pub const ALL: [Self; 2] = [Self::Default, Self::Sm];

    /// 写入 `data-size` 的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Sm => "sm",
        }
    }
}

/// `NativeSelect` 外层包装容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn native_select_wrapper_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/native-select relative w-fit has-[[data-slot=native-select]:disabled]:opacity-50"
    )
}

/// `NativeSelect` 触发器的编译期 nova 配方表（`Origin::Components`；支持 LTR/RTL 逻辑留白）。
#[must_use]
pub fn native_select_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex items-center border-input text-foreground data-placeholder:text-muted-foreground dark:bg-input/30 dark:hover:bg-input/50 focus-visible:border-ring focus-visible:ring-focus focus-visible:ring-ring/50 aria-invalid:border-destructive dark:aria-invalid:border-destructive/50 aria-invalid:ring-focus aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 h-8 w-full min-w-0 rounded-control border bg-transparent py-1 pe-8 ps-2.5 text-sm transition-colors outline-none select-none cursor-pointer disabled:pointer-events-none disabled:cursor-not-allowed data-[size=sm]:h-7 data-[size=sm]:rounded-[min(var(--radius-md),10px)] data-[size=sm]:py-0.5 [&>text]:min-w-0 [&>text]:truncate forced-colors:border-border forced-colors:bg-[Canvas] forced-colors:text-[CanvasText]"
    )
}

/// `NativeSelect` 尾部下拉箭头图标的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn native_select_icon_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-muted-foreground pointer-events-none absolute top-1/2 end-2.5 size-4 -translate-y-1/2 select-none"
    )
}

/// `NativeSelect` 锚定弹层列表面板的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn native_select_popup_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "z-50 flex flex-col gap-0.5 min-w-40 max-h-60 overflow-y-auto rounded-lg border border-border bg-popover text-popover-foreground p-1 shadow-md outline-none forced-colors:bg-[Canvas] forced-colors:text-[CanvasText] forced-colors:border-border"
    )
}

/// `NativeSelectOption` 单个选项行的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn native_select_option_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-sm text-popover-foreground bg-transparent select-none outline-none cursor-pointer hover:bg-accent hover:text-accent-foreground focus:bg-accent focus:text-accent-foreground data-selected:font-medium disabled:pointer-events-none disabled:opacity-50 forced-colors:bg-[Canvas] forced-colors:text-[CanvasText] forced-colors:focus:bg-[Highlight] forced-colors:focus:text-[HighlightText]"
    )
}

fn native_select_option_check_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "size-3.5 shrink-0 text-primary forced-colors:text-current data-hidden:hidden"
    )
}

/// `NativeSelectOptGroup` 选项分组容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn native_select_optgroup_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex flex-col gap-0.5 py-1"
    )
}

/// `NativeSelectOptGroup` 分组标题行的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn native_select_optgroup_label_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "px-2 py-1 text-xs font-medium text-muted-foreground select-none"
    )
}

/// shadcn nova 皮肤的 `NativeSelect` 下拉选择组件。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn NativeSelect(
    context: NativeSelectContext,
    #[optional] size: NativeSelectSize,
    #[optional] aria_label: Option<Read<String>>,
    #[optional] labelled_by: Option<ElementRef>,
    #[optional] described_by: Option<ElementRef>,
    #[optional] invalid: BoolProp,
    #[optional] controller: Option<NativeSelectController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let size_str = size.as_str();
    let wrapper_skin = PartContext::new()
        .attr(attr("data-slot", "native-select-wrapper"))
        .attr(attr("data-size", size_str))
        .sheet(native_select_wrapper_recipe())
        .class_input(class);
    let wrapper_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(wrapper_skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = wrapper_skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        }),
    };

    let trigger_skin = PartContext::new()
        .attr(attr("data-slot", "native-select"))
        .attr(attr("data-size", size_str))
        .sheet(native_select_recipe());
    let trigger_render = PartRenderer::from(move |base_part: PartContext| {
        let merged = trigger_skin.merge(base_part);
        view! { root = ::zenui_runtime; <view part={merged} /> }
    });

    let icon_part = PartContext::new()
        .attr(attr("data-slot", "native-select-icon"))
        .sheet(native_select_icon_recipe());
    let accessory = Children::from(move || {
        view! {
            root = ::zenui_runtime;
            <icon glyph={zenui_icons_lucide::CHEVRON_DOWN} aria:hidden={true} part={icon_part} />
        }
    });

    let popup_skin = PartContext::new()
        .attr(attr("data-slot", "native-select-popup"))
        .sheet(native_select_popup_recipe());
    let popup_render = PartRenderer::from(move |base_part: PartContext| {
        let merged = popup_skin.merge(base_part);
        view! { root = ::zenui_runtime; <view part={merged} /> }
    });

    view! {
        root = ::zenui_runtime;
        <UiNativeSelect
            context={context}
            aria_label={aria_label}
            labelled_by={labelled_by}
            described_by={described_by}
            invalid={invalid}
            controller={controller}
            render={wrapper_render}
            trigger_render={trigger_render}
            trigger_accessory={accessory}
            popup_render={popup_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `NativeSelectOption` 单个选项部件。
#[allow(
    unused_braces,
    reason = "view! macro expressions use braced attribute values"
)]
#[component(root = ::zenui_runtime)]
pub fn NativeSelectOption(
    context: NativeSelectContext,
    value: impl Into<String>,
    label: impl Into<String>,
    #[optional] disabled: BoolProp,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let value: String = value.into();
    let label: String = label.into();
    let skin = PartContext::new()
        .attr(attr("data-slot", "native-select-option"))
        .sheet(native_select_option_recipe())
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

    let body = match children {
        Some(children) => children,
        None => {
            let selected = context.is_selected(value.clone());
            let hide_check = Read::from(memo(move || {
                !selected.clone().read_tracked().unwrap_or(false)
            }));
            let text_label = label.clone();
            let check_part = PartContext::new()
                .attr(attr("data-hidden", hide_check))
                .sheet(native_select_option_check_sheet());
            Children::from(move || {
                view! {
                    root = ::zenui_runtime;
                    <text class="truncate">{once(text_label)}</text>
                    <icon
                        glyph={zenui_icons_lucide::CHECK}
                        aria:hidden={true}
                        part={check_part}
                    />
                }
            })
        }
    };

    view! {
        root = ::zenui_runtime;
        <UiNativeSelectOption
            context={context}
            value={value}
            label={label}
            disabled={disabled}
            render={composed_render}
            children={body}
        />
    }
}

/// shadcn nova 皮肤的 `NativeSelectOptGroup` 选项分组部件。
#[component(root = ::zenui_runtime)]
pub fn NativeSelectOptGroup(
    label: impl Into<String>,
    #[optional] disabled: BoolProp,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let label: String = label.into();
    let group_skin = PartContext::new()
        .attr(attr("data-slot", "native-select-optgroup"))
        .sheet(native_select_optgroup_recipe())
        .class_input(class);
    let group_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(group_skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = group_skin.merge(base_part);
            view! { root = ::zenui_runtime; <view part={merged} /> }
        }),
    };
    let label_skin = PartContext::new()
        .attr(attr("data-slot", "native-select-optgroup-label"))
        .sheet(native_select_optgroup_label_recipe());
    let label_render = PartRenderer::from(move |base_part: PartContext| {
        let merged = label_skin.merge(base_part);
        view! { root = ::zenui_runtime; <view part={merged} /> }
    });

    view! {
        root = ::zenui_runtime;
        <UiNativeSelectOptGroup
            label={label}
            disabled={disabled}
            label_render={label_render}
            render={group_render}
            children={children}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CapabilityMatrix, CascadeDirection, Compose, ComposeInput, ElementTree, Environment, Facts,
        ForcedColorsPref, Inherited, InlineDecl, LengthPercentage, NodeFacts, PseudoStateFlags,
        Resolve, ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        NativeSelectSize, native_select_icon_recipe, native_select_optgroup_label_recipe,
        native_select_optgroup_recipe, native_select_option_check_sheet,
        native_select_option_recipe, native_select_popup_recipe, native_select_recipe,
        native_select_wrapper_recipe,
    };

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

    fn pad_px(value: LengthPercentage) -> f64 {
        match value {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px LengthPercentage, got {other:?}"),
        }
    }

    #[test]
    fn native_select_recipes_compile_and_resolve_sizes_rtl_disabled_invalid_and_hc() {
        for sheet in [
            native_select_wrapper_recipe(),
            native_select_recipe(),
            native_select_icon_recipe(),
            native_select_popup_recipe(),
            native_select_option_recipe(),
            native_select_optgroup_recipe(),
            native_select_optgroup_label_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }

        let theme = Theme::light();
        let env = themed_env(theme.clone());
        let destructive = theme.color(ColorToken::Destructive).expect("destructive");

        let trigger_set =
            Compose::run(ComposeInput::new().with_recipe(native_select_recipe())).unwrap();
        for (size, exp_h) in [
            (NativeSelectSize::Default, 32.0),
            (NativeSelectSize::Sm, 28.0),
        ] {
            let style = Resolve::run_with_written(ResolveInput::new(
                trigger_set,
                &Facts::standalone(attach(
                    NodeFacts::new("view")
                        .with_attr("role", "combobox")
                        .with_attr("data-slot", "native-select")
                        .with_attr("data-size", size.as_str()),
                    native_select_recipe(),
                )),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("trigger")
            .style;
            assert!((size_px(style.layout.height) - exp_h).abs() < 0.05);
        }

        // LTR/RTL logical padding: ps-2.5 (10px), pe-8 (32px).
        for (dir, exp_left, exp_right) in [
            (CascadeDirection::Ltr, 10.0, 32.0),
            (CascadeDirection::Rtl, 32.0, 10.0),
        ] {
            let mut dir_env = env.clone();
            dir_env.direction = dir;
            let mut facts = attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "native-select")
                    .with_attr("data-size", "default"),
                native_select_recipe(),
            );
            facts.direction = Some(dir);
            let style = Resolve::run_with_written(ResolveInput::new(
                trigger_set,
                &Facts::standalone(facts),
                &Inherited::root(&dir_env),
                &dir_env,
                ThemeGeneration::INITIAL,
            ))
            .expect("dir trigger")
            .style;
            assert!((pad_px(style.layout.padding.left) - exp_left).abs() < 0.05);
            assert!((pad_px(style.layout.padding.right) - exp_right).abs() < 0.05);
        }

        // Wrapper dims when inner native-select is :disabled.
        let wrapper_set =
            Compose::run(ComposeInput::new().with_recipe(native_select_wrapper_recipe())).unwrap();
        let mut tree = ElementTree::new();
        let wrap_id = tree
            .add_node(
                None,
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "native-select-wrapper"),
                    native_select_wrapper_recipe(),
                ),
            )
            .unwrap();
        tree.add_node(
            Some(wrap_id),
            NodeFacts::new("view")
                .with_attr("data-slot", "native-select")
                .with_states(PseudoStateFlags::DISABLED),
        )
        .unwrap();
        let wrap_disabled = Resolve::run_with_written(ResolveInput::new(
            wrapper_set,
            &Facts::in_tree(Arc::new(tree), wrap_id),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("disabled wrapper")
        .style;
        assert!((wrap_disabled.paint.opacity.to_f64() - 0.5).abs() < 0.01);

        // aria-invalid trigger border & ring.
        let inv = Resolve::run_with_written(ResolveInput::new(
            trigger_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "native-select")
                    .with_attr("aria-invalid", "true"),
                native_select_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("invalid trigger")
        .style;
        assert_eq!(inv.paint.border_color.top.0, destructive);
        assert!(!inv.paint.box_shadow.as_deref().unwrap_or(&[]).is_empty());

        // Forced-colors unmasked check on focused option + child check icon inheritance.
        let opt_set =
            Compose::run(ComposeInput::new().with_recipe(native_select_option_recipe())).unwrap();
        let check_set =
            Compose::run(ComposeInput::new().with_recipe(native_select_option_check_sheet()))
                .unwrap();
        let primary = theme.color(ColorToken::Primary).expect("primary");
        let light_opt = Resolve::run_with_written(ResolveInput::new(
            opt_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("role", "option"),
                native_select_option_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("light option")
        .style;
        let light_check = Resolve::run_with_written(ResolveInput::new(
            check_set,
            &Facts::standalone(attach(
                NodeFacts::new("icon"),
                native_select_option_check_sheet(),
            )),
            &Inherited::from_parent(&light_opt),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("light check icon")
        .style;
        assert_eq!(
            light_check.text.color.0, primary,
            "normal-mode NativeSelectOption check icon must keep text-primary"
        );

        let mut hc_env = env;
        hc_env.forced_colors = ForcedColorsPref::Active;
        let fca_none = InlineDecl::parse_single_property(
            "forced-color-adjust",
            "none",
            CapabilityMatrix::CURRENT,
        )
        .expect("inline decl");
        let hc_opt = Resolve::run_with_extra_inline(
            ResolveInput::new(
                opt_set,
                &Facts::standalone(attach(
                    NodeFacts::new("view")
                        .with_attr("role", "option")
                        .with_states(PseudoStateFlags::FOCUS),
                    native_select_option_recipe(),
                )),
                &Inherited::root(&hc_env),
                &hc_env,
                ThemeGeneration::INITIAL,
            ),
            &fca_none,
        )
        .expect("hc focused option")
        .style;
        assert_eq!(
            hc_opt.paint.background_color,
            hc_env.system_colors.highlight
        );
        assert_eq!(hc_opt.text.color, hc_env.system_colors.highlight_text);

        // Default forced-color-adjust: auto — check icon must inherit HighlightText on focused
        // option and CanvasText on unfocused option (never CanvasText over Highlight).
        let hc_focused_opt = Resolve::run_with_written(ResolveInput::new(
            opt_set,
            &Facts::standalone(attach(
                NodeFacts::new("view")
                    .with_attr("role", "option")
                    .with_states(PseudoStateFlags::FOCUS),
                native_select_option_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc focused option auto")
        .style;
        let hc_focused_check = Resolve::run_with_written(ResolveInput::new(
            check_set,
            &Facts::standalone(attach(
                NodeFacts::new("icon"),
                native_select_option_check_sheet(),
            )),
            &Inherited::from_parent(&hc_focused_opt),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc focused check icon")
        .style;
        assert_eq!(
            hc_focused_check.text.color, hc_env.system_colors.highlight_text,
            "forced-colors check icon inside focused option must inherit HighlightText over Highlight"
        );

        let hc_idle_opt = Resolve::run_with_written(ResolveInput::new(
            opt_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("role", "option"),
                native_select_option_recipe(),
            )),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc idle option auto")
        .style;
        let hc_idle_check = Resolve::run_with_written(ResolveInput::new(
            check_set,
            &Facts::standalone(attach(
                NodeFacts::new("icon"),
                native_select_option_check_sheet(),
            )),
            &Inherited::from_parent(&hc_idle_opt),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc idle check icon")
        .style;
        assert_eq!(
            hc_idle_check.text.color, hc_env.system_colors.canvas_text,
            "forced-colors check icon inside unfocused option must inherit CanvasText over Canvas"
        );
    }
}
