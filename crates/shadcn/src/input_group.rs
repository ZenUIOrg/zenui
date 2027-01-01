//! shadcn `--base ui-sdk`（nova 风格）的 `InputGroup` 组合输入皮肤家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/input-group.tsx` 与 `style-nova.css`（`.cn-input-group*`）：
//! - 提供 6 个部件：[`InputGroup`]、[`InputGroupAddon`]、[`InputGroupButton`]、
//!   [`InputGroupText`]、[`InputGroupInput`] 与 [`InputGroupTextarea`]；
//! - 内嵌输入框剥离自身边框与焦点环并发布 `data-slot="input-group-control"`，由外层
//!   [`InputGroup`] 经 `:has()` 统一承担聚焦环、错误红框与禁用底色；
//! - 四个附着方位（`InlineStart` / `InlineEnd` / `BlockStart` / `BlockEnd`）全量采用逻辑属性
//!   （`ps-*`/`pe-*`/`ms-*`/`me-*`），在 LTR 与 RTL 下自动镜像；
//! - [`InputGroupAddon`] 支持显式 `target: Option<ElementRef>` 点击聚焦关联输入，
//!   同时 [`InputGroupButton`] 默认为 `ButtonType::Button` 且消费点击冒泡避免误抢焦点。

use zenui_macro::{component, recipe, view};
use zenui_runtime::ElementRef;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::Role;
use zenui_ui::{
    BoolProp, Button as UiButton, ButtonType, Input as UiInput, InputController, InputSubmit,
    InputValue, StringChange, TextareaSubmitShortcut,
};
use zenui_view::{
    Children, ClassInput, ClickEvent, PartContext, PartRenderer, Read, attr, on_click,
    semantic_role,
};

use crate::button::{ButtonSize, ButtonVariant, button_variants};
use crate::input::input_recipe;
use crate::textarea::textarea_recipe;

/// [`InputGroupAddon`] 在组合输入容器中的附着方位（镜像 `data-align`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputGroupAddonAlign {
    /// 行首附着（默认，LTR 在左、RTL 在右）。
    #[default]
    InlineStart,
    /// 行尾附着（LTR 在右、RTL 在左）。
    InlineEnd,
    /// 顶部块级附着（自动切为纵向堆叠 `flex-col h-auto`）。
    BlockStart,
    /// 底部块级附着（自动切为纵向堆叠 `flex-col h-auto`）。
    BlockEnd,
}

impl InputGroupAddonAlign {
    /// 全部 4 种附着方位。
    pub const ALL: [Self; 4] = [
        Self::InlineStart,
        Self::InlineEnd,
        Self::BlockStart,
        Self::BlockEnd,
    ];

    /// 写入 `data-align` 的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InlineStart => "inline-start",
            Self::InlineEnd => "inline-end",
            Self::BlockStart => "block-start",
            Self::BlockEnd => "block-end",
        }
    }
}

/// [`InputGroupButton`] 的紧凑尺寸档位（镜像 `data-size`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputGroupButtonSize {
    /// 超小文本按钮（24px 高，适配 32px 单行组合输入，默认）。
    #[default]
    Xs,
    /// 标准紧凑文本按钮（32px 高，适配多行或块级工具栏）。
    Sm,
    /// 超小正方形图标按钮（24×24，适配 32px 单行组合输入）。
    IconXs,
    /// 标准正方形图标按钮（32×32，适配多行或块级工具栏）。
    IconSm,
}

impl InputGroupButtonSize {
    /// 全部 4 种尺寸档位。
    pub const ALL: [Self; 4] = [Self::Xs, Self::Sm, Self::IconXs, Self::IconSm];

    /// 写入 `data-size` 的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Xs => "xs",
            Self::Sm => "sm",
            Self::IconXs => "icon-xs",
            Self::IconSm => "icon-sm",
        }
    }
}

/// `InputGroup` 容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn input_group_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/input-group relative flex w-full min-w-0 items-center outline-none h-8 rounded-control border border-input bg-transparent dark:bg-input/30 transition-colors has-[>text-input[multiline]]:h-auto has-[[data-slot=input-group-control]:focus-visible]:border-ring has-[[data-slot=input-group-control]:focus-visible]:ring-focus has-[[data-slot=input-group-control]:focus-visible]:ring-ring/50 has-[[data-slot][aria-invalid=true]]:border-destructive dark:has-[[data-slot][aria-invalid=true]]:border-destructive/50 has-[[data-slot][aria-invalid=true]]:ring-focus has-[[data-slot][aria-invalid=true]]:ring-destructive/20 dark:has-[[data-slot][aria-invalid=true]]:ring-destructive/40 has-[[data-slot=input-group-control]:disabled]:bg-input/50 dark:has-[[data-slot=input-group-control]:disabled]:bg-input/80 has-[[data-slot=input-group-control]:disabled]:opacity-50 data-[disabled=true]:bg-input/50 data-[disabled=]:bg-input/50 dark:data-[disabled=true]:bg-input/80 dark:data-[disabled=]:bg-input/80 data-[disabled=true]:opacity-50 data-[disabled=]:opacity-50 in-data-[slot=combobox-content]:focus-within:border-inherit in-data-[slot=combobox-content]:focus-within:ring-0 has-[>[data-align=block-end]]:h-auto has-[>[data-align=block-end]]:flex-col has-[>[data-align=block-start]]:h-auto has-[>[data-align=block-start]]:flex-col has-[>[data-align=block-end]]:[&>text-input:not([multiline])]:pt-3 has-[>[data-align=block-start]]:[&>text-input:not([multiline])]:pb-3 has-[>[data-align=inline-end]]:[&>text-input:not([multiline])]:pe-1.5 has-[>[data-align=inline-start]]:[&>text-input:not([multiline])]:ps-1.5 forced-colors:border-border"
    )
}

fn input_group_addon_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex h-auto shrink-0 cursor-text items-center justify-center gap-2 text-sm font-medium text-muted-foreground select-none [&>[data-slot=kbd]]:rounded-[calc(var(--radius)-5px)] [&>icon:not([class*='size-'])]:size-4"
    )
}

fn input_group_addon_align_sheet(align: InputGroupAddonAlign) -> &'static Sheet {
    match align {
        InputGroupAddonAlign::InlineStart => recipe!(
            root = ::zenui_runtime;
            "order-first ps-2 has-[>button]:ms-[-0.3rem] has-[>[data-slot=kbd]]:ms-[-0.15rem]"
        ),
        InputGroupAddonAlign::InlineEnd => recipe!(
            root = ::zenui_runtime;
            "order-last pe-2 has-[>button]:me-[-0.3rem] has-[>[data-slot=kbd]]:me-[-0.15rem]"
        ),
        InputGroupAddonAlign::BlockStart => recipe!(
            root = ::zenui_runtime;
            "order-first w-full justify-start px-2.5 pt-2 pb-1.5 group-has-[>text-input:not([multiline])]/input-group:pt-2 [.border-b]:pb-2 [.border-b]:border-border"
        ),
        InputGroupAddonAlign::BlockEnd => recipe!(
            root = ::zenui_runtime;
            "order-last w-full justify-start px-2.5 pt-1.5 pb-2 group-has-[>text-input:not([multiline])]/input-group:pb-2 [.border-t]:pt-2 [.border-t]:border-border"
        ),
    }
}

/// 返回 `InputGroupAddon` 的两张有序编译期 nova 配方表 `[base, align]`。
#[must_use]
pub fn input_group_addon_variants(align: InputGroupAddonAlign) -> [&'static Sheet; 2] {
    [
        input_group_addon_base_sheet(),
        input_group_addon_align_sheet(align),
    ]
}

fn input_group_button_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex items-center gap-2 text-sm shadow-none group-has-[[data-slot=input-group-control]:disabled]/input-group:disabled:opacity-100 group-has-[[data-slot=input-group-control]:disabled]/input-group:aria-disabled:opacity-100 group-data-[disabled=true]/input-group:disabled:opacity-100 group-data-[disabled=true]/input-group:aria-disabled:opacity-100 group-data-[disabled=]/input-group:disabled:opacity-100 group-data-[disabled=]/input-group:aria-disabled:opacity-100"
    )
}

fn input_group_button_size_sheet(size: InputGroupButtonSize) -> &'static Sheet {
    match size {
        InputGroupButtonSize::Xs => recipe!(
            root = ::zenui_runtime;
            "h-6 gap-1 rounded-[calc(var(--radius)-3px)] px-1.5 [&>icon:not([class*='size-'])]:size-3.5"
        ),
        InputGroupButtonSize::Sm => recipe!(
            root = ::zenui_runtime;
            "h-8 gap-1.5 rounded-md px-2.5 [&>icon:not([class*='size-'])]:size-4"
        ),
        InputGroupButtonSize::IconXs => recipe!(
            root = ::zenui_runtime;
            "size-6 rounded-[calc(var(--radius)-3px)] p-0 has-[>icon]:p-0 [&>icon:not([class*='size-'])]:size-3.5"
        ),
        InputGroupButtonSize::IconSm => recipe!(
            root = ::zenui_runtime;
            "size-8 rounded-md p-0 has-[>icon]:p-0 [&>icon:not([class*='size-'])]:size-4"
        ),
    }
}

/// 返回 `InputGroupButton` 的两张有序编译期 nova 配方表 `[base, size]`。
#[must_use]
pub fn input_group_button_variants(size: InputGroupButtonSize) -> [&'static Sheet; 2] {
    [
        input_group_button_base_sheet(),
        input_group_button_size_sheet(size),
    ]
}

/// `InputGroupText` 纯文本/图标附着槽的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn input_group_text_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex items-center gap-2 text-sm text-muted-foreground [&_icon]:pointer-events-none [&_icon:not([class*='size-'])]:size-4"
    )
}

/// `InputGroupInput` 内嵌单行输入的覆写配方表（剥离边框、背景与焦点环并弹性占满；
/// 禁用态透明度交由外层 `InputGroup` 的 `has-[[data-slot=input-group-control]:disabled]:opacity-50`
/// 与 `data-[disabled]:opacity-50` 统一承担，避免 0.25 双重淡化与嵌套不透明度组；
/// 块级附着纵向排布时切回 `flex-auto`，防止 `flex-basis: 0%` 在 `flex-col h-auto` 容器内导致高度塌陷溢出）。
#[must_use]
pub fn input_group_input_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex-1 min-w-0 h-auto min-h-0 group-has-[>[data-align=block-start]]/input-group:flex-auto group-has-[>[data-align=block-end]]/input-group:flex-auto rounded-none border-0 bg-transparent shadow-none ring-0 [box-shadow:none] focus-visible:border-transparent focus-visible:ring-0 focus-visible:[box-shadow:none] disabled:bg-transparent disabled:opacity-100 aria-invalid:border-transparent aria-invalid:ring-0 aria-invalid:[box-shadow:none] dark:bg-transparent dark:disabled:bg-transparent forced-colors:border-0 forced-colors:bg-transparent"
    )
}

/// `InputGroupTextarea` 内嵌多行文本域的覆写配方表（剥离边框、背景与焦点环并弹性占满；
/// 采用 `flex-auto` 保留固有 `rows`/`min-h-16` 高度，防止在 `flex-col h-auto` 组合容器内被 `flex-basis: 0%` 压扁溢出；
/// 禁用态透明度交由外层 `InputGroup` 统一承担）。
#[must_use]
pub fn input_group_textarea_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex-auto min-w-0 rounded-none border-0 bg-transparent py-2 shadow-none ring-0 [box-shadow:none] focus-visible:border-transparent focus-visible:ring-0 focus-visible:[box-shadow:none] disabled:bg-transparent disabled:opacity-100 aria-invalid:border-transparent aria-invalid:ring-0 aria-invalid:[box-shadow:none] dark:bg-transparent dark:disabled:bg-transparent forced-colors:border-0 forced-colors:bg-transparent"
    )
}

/// shadcn nova 皮肤的 `InputGroup` 容器部件。
#[component(root = ::zenui_runtime)]
pub fn InputGroup(
    #[optional] disabled: BoolProp,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Group))
        .attr(attr("data-slot", "input-group"))
        .sheet(input_group_recipe())
        .class_input(class);
    if !disabled.is_static_false() {
        part = part.attr(attr("data-disabled", disabled.as_fail_closed_read()));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `InputGroupAddon` 附着槽（支持 4 种方位与点击聚焦关联输入）。
#[component(root = ::zenui_runtime)]
pub fn InputGroupAddon(
    #[optional] align: InputGroupAddonAlign,
    #[optional] target: Option<ElementRef>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let [base, align_sheet] = input_group_addon_variants(align);
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Group))
        .attr(attr("data-slot", "input-group-addon"))
        .attr(attr("data-align", align.as_str()))
        .sheet(base)
        .sheet(align_sheet)
        .class_input(class);
    if let Some(target_ref) = target {
        part = part.attr(on_click(move |_: &mut ClickEvent| {
            let _ = target_ref.focus();
        }));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `InputGroupButton` 内嵌操作按钮（默认 `Ghost` + `Xs` + `ButtonType::Button`）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn InputGroupButton(
    #[optional] variant: Option<ButtonVariant>,
    #[optional] size: InputGroupButtonSize,
    #[optional] button_type: ButtonType,
    #[optional] disabled: BoolProp,
    #[optional] focusable_when_disabled: BoolProp,
    #[optional] pending: BoolProp,
    #[optional] pending_announcement: Option<String>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let resolved_variant = variant.unwrap_or(ButtonVariant::Ghost);
    let [btn_base, btn_var, _] = button_variants(resolved_variant, ButtonSize::Default);
    let [ig_base, ig_size] = input_group_button_variants(size);

    let mut skin = PartContext::new()
        .attr(attr("data-slot", "button"))
        .attr(attr("data-variant", resolved_variant.as_str()))
        .attr(attr("data-size", size.as_str()))
        .sheet(btn_base)
        .sheet(btn_var)
        .sheet(ig_base)
        .sheet(ig_size)
        .class_input(class);
    if button_type == ButtonType::Button {
        // 阻止点击事件冒泡到外层 InputGroupAddon，避免点击按钮后把焦点抢走回输入框。
        skin = skin.attr(on_click(|event: &mut ClickEvent| {
            event.consume();
        }));
    }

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

/// shadcn nova 皮肤的 `InputGroupText` 附着文字/图标包装部件。
#[component(root = ::zenui_runtime)]
pub fn InputGroupText(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "input-group-text"))
        .sheet(input_group_text_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `InputGroupInput` 内嵌单行输入（发布 `data-slot="input-group-control"`）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn InputGroupInput(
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
        .attr(attr("data-slot", "input-group-control"))
        .sheet(input_recipe())
        .sheet(input_group_input_recipe())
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

/// shadcn nova 皮肤的 `InputGroupTextarea` 内嵌多行文本域（发布 `data-slot="input-group-control"`）。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn InputGroupTextarea(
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
        .attr(attr("data-slot", "input-group-control"))
        .sheet(textarea_recipe())
        .sheet(input_group_textarea_recipe())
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
        CascadeDirection, ColorSchemePref, Compose, ComposeInput, ElementTree, Environment, Facts,
        FlexDirectionVal, Inherited, LengthPercentage, NodeFacts, PseudoStateFlags, Resolve,
        ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        InputGroupAddonAlign, InputGroupButtonSize, input_group_addon_variants,
        input_group_button_variants, input_group_input_recipe, input_group_recipe,
        input_group_text_recipe, input_group_textarea_recipe,
    };
    use crate::button::{ButtonSize, ButtonVariant, button_variants};
    use crate::input::input_recipe;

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

    fn pad_px(value: LengthPercentage) -> f64 {
        match value {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px LengthPercentage, got {other:?}"),
        }
    }

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px SizeValue, got {other:?}"),
        }
    }

    #[test]
    fn input_group_recipes_compile_and_resolve_focus_invalid_block_rtl_and_button_sizes() {
        assert!(input_group_recipe().is_compiled());
        assert!(input_group_text_recipe().is_compiled());
        assert!(input_group_input_recipe().is_compiled());
        assert!(input_group_textarea_recipe().is_compiled());
        for align in InputGroupAddonAlign::ALL {
            for sheet in input_group_addon_variants(align) {
                assert!(sheet.is_compiled());
            }
        }
        for size in InputGroupButtonSize::ALL {
            for sheet in input_group_button_variants(size) {
                assert!(sheet.is_compiled());
            }
        }

        let theme = Theme::light();
        let env = themed_env(theme.clone());
        let ring = theme.color(ColorToken::Ring).expect("ring");
        let destructive = theme.color(ColorToken::Destructive).expect("destructive");

        let group_set =
            Compose::run(ComposeInput::new().with_recipe(input_group_recipe())).unwrap();

        // 1. Inner focus-visible control lights up the outer InputGroup ring, while inner input itself drops border & ring.
        let mut tree = ElementTree::new();
        let group_id = tree
            .add_node(
                None,
                attach(
                    NodeFacts::new("view")
                        .with_attr("role", "group")
                        .with_attr("data-slot", "input-group"),
                    input_group_recipe(),
                ),
            )
            .unwrap();
        let ctrl_id = tree
            .add_node(
                Some(group_id),
                attach(
                    attach(
                        NodeFacts::new("text-input")
                            .with_attr("data-slot", "input-group-control")
                            .with_states(PseudoStateFlags::FOCUS_VISIBLE),
                        input_recipe(),
                    ),
                    input_group_input_recipe(),
                ),
            )
            .unwrap();
        let tree = Arc::new(tree);
        let group_focused = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::in_tree(Arc::clone(&tree), group_id),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("focused input group")
        .style;
        assert_eq!(group_focused.paint.border_color.top.0, ring);
        assert!(
            !group_focused
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "InputGroup must show 3px ring when inner input-group-control is focus-visible"
        );

        let ctrl_set = Compose::run(
            ComposeInput::new()
                .with_recipe(input_recipe())
                .with_recipe(input_group_input_recipe()),
        )
        .unwrap();
        let ctrl_style = Resolve::run_with_written(ResolveInput::new(
            ctrl_set,
            &Facts::in_tree(Arc::clone(&tree), ctrl_id),
            &Inherited::from_parent(&group_focused),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("inner control")
        .style;
        assert!((ctrl_style.layout.border_width.top.to_f64_px() - 0.0).abs() < 0.01);
        assert!(
            ctrl_style
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "inner InputGroupInput must suppress its own focus ring"
        );
        assert!((ctrl_style.layout.flex_grow.to_f64() - 1.0).abs() < 1e-4);

        // 2. Invalid control lights up outer destructive border & ring.
        let mut inv_tree = ElementTree::new();
        let inv_group = inv_tree
            .add_node(
                None,
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "input-group"),
                    input_group_recipe(),
                ),
            )
            .unwrap();
        inv_tree
            .add_node(
                Some(inv_group),
                NodeFacts::new("text-input")
                    .with_attr("data-slot", "input-group-control")
                    .with_attr("aria-invalid", "true"),
            )
            .unwrap();
        let inv_style = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::in_tree(Arc::new(inv_tree), inv_group),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("invalid group")
        .style;
        assert_eq!(inv_style.paint.border_color.top.0, destructive);
        assert!(
            !inv_style
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty()
        );

        // 3. Block-end addon switches InputGroup to flex-col + h-auto.
        let mut blk_tree = ElementTree::new();
        let blk_group = blk_tree
            .add_node(
                None,
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "input-group"),
                    input_group_recipe(),
                ),
            )
            .unwrap();
        blk_tree
            .add_node(
                Some(blk_group),
                NodeFacts::new("view")
                    .with_attr("data-slot", "input-group-addon")
                    .with_attr("data-align", "block-end"),
            )
            .unwrap();
        let blk_style = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::in_tree(Arc::new(blk_tree), blk_group),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("block-end group")
        .style;
        assert_eq!(blk_style.layout.flex_direction, FlexDirectionVal::Column);
        assert!(matches!(blk_style.layout.height, SizeValue::Auto));

        // 4. Inline-start addon flips logical ps-1.5 padding on the inner single-line input across LTR/RTL.
        let combined_set = Compose::run(
            ComposeInput::new()
                .with_recipe(input_group_recipe())
                .with_recipe(input_recipe())
                .with_recipe(input_group_input_recipe()),
        )
        .unwrap();
        for (dir, exp_left, exp_right) in [
            (CascadeDirection::Ltr, 6.0, 10.0),
            (CascadeDirection::Rtl, 10.0, 6.0),
        ] {
            let mut dir_env = env.clone();
            dir_env.direction = dir;
            let mut dir_tree = ElementTree::new();
            let mut grp_facts = attach(
                NodeFacts::new("view").with_attr("data-slot", "input-group"),
                input_group_recipe(),
            );
            grp_facts.direction = Some(dir);
            let grp = dir_tree.add_node(None, grp_facts).unwrap();
            dir_tree
                .add_node(
                    Some(grp),
                    NodeFacts::new("view")
                        .with_attr("data-slot", "input-group-addon")
                        .with_attr("data-align", "inline-start"),
                )
                .unwrap();
            let mut inp_facts = attach(
                attach(
                    NodeFacts::new("text-input").with_attr("data-slot", "input-group-control"),
                    input_recipe(),
                ),
                input_group_input_recipe(),
            );
            inp_facts.direction = Some(dir);
            let inp = dir_tree.add_node(Some(grp), inp_facts).unwrap();
            let dir_tree = Arc::new(dir_tree);
            let inp_style = Resolve::run_with_written(ResolveInput::new(
                combined_set,
                &Facts::in_tree(dir_tree, inp),
                &Inherited::root(&dir_env),
                &dir_env,
                ThemeGeneration::INITIAL,
            ))
            .expect("rtl input padding")
            .style;
            assert!(
                (pad_px(inp_style.layout.padding.left) - exp_left).abs() < 0.05,
                "{dir:?} left padding mismatch"
            );
            assert!(
                (pad_px(inp_style.layout.padding.right) - exp_right).abs() < 0.05,
                "{dir:?} right padding mismatch"
            );
        }

        // 5. Disabled InputGroupInput keeps opacity 1.0 while outer InputGroup owns 0.5 (no 0.25 double-dimming or nested opacity layer).
        let mut dis_tree = ElementTree::new();
        let dis_grp = dis_tree
            .add_node(
                None,
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "input-group"),
                    input_group_recipe(),
                ),
            )
            .unwrap();
        let dis_ctrl = dis_tree
            .add_node(
                Some(dis_grp),
                attach(
                    attach(
                        NodeFacts::new("text-input")
                            .with_attr("data-slot", "input-group-control")
                            .with_states(PseudoStateFlags::DISABLED),
                        input_recipe(),
                    ),
                    input_group_input_recipe(),
                ),
            )
            .unwrap();
        let dis_tree = Arc::new(dis_tree);
        let dis_grp_style = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::in_tree(Arc::clone(&dis_tree), dis_grp),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("disabled group")
        .style;
        assert!((dis_grp_style.paint.opacity.to_f64() - 0.5).abs() < 0.01);
        let dis_ctrl_style = Resolve::run_with_written(ResolveInput::new(
            ctrl_set,
            &Facts::in_tree(dis_tree, dis_ctrl),
            &Inherited::from_parent(&dis_grp_style),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("disabled ctrl")
        .style;
        assert!(
            (dis_ctrl_style.paint.opacity.to_f64() - 1.0).abs() < 0.01,
            "disabled InputGroupInput must keep opacity 1.0 so outer InputGroup owns single-pass 0.5 dimming"
        );
        assert!(
            dis_ctrl_style
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "InputGroupInput must emit no residual box-shadow layers in base/disabled states"
        );

        // 5b. InputGroupTextarea keeps flex-basis: auto (preventing flex-col h-auto height collapse)
        // and InputGroupAddon keeps flex-shrink: 0.
        let ta_set = Compose::run(
            ComposeInput::new()
                .with_recipe(crate::textarea::textarea_recipe())
                .with_recipe(input_group_textarea_recipe()),
        )
        .unwrap();
        let ta_facts = attach(
            attach(
                NodeFacts::new("text-input")
                    .with_attr("data-slot", "input-group-control")
                    .with_attr("multiline", "true"),
                crate::textarea::textarea_recipe(),
            ),
            input_group_textarea_recipe(),
        );
        let ta_style = Resolve::run_with_written(ResolveInput::new(
            ta_set,
            &Facts::standalone(ta_facts),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("input group textarea")
        .style;
        assert!(
            matches!(ta_style.layout.flex_basis, SizeValue::Auto),
            "InputGroupTextarea must use flex-basis: auto so flex-col h-auto groups never collapse"
        );
        assert!(
            ta_style
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "InputGroupTextarea must emit no residual box-shadow layers"
        );
        let [addon_base, addon_align] =
            input_group_addon_variants(InputGroupAddonAlign::InlineStart);
        let addon_set = Compose::run(
            ComposeInput::new()
                .with_recipe(addon_base)
                .with_recipe(addon_align),
        )
        .unwrap();
        let addon_style = Resolve::run_with_written(ResolveInput::new(
            addon_set,
            &Facts::standalone(attach(
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "input-group-addon"),
                    addon_base,
                ),
                addon_align,
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("addon style")
        .style;
        assert!((addon_style.layout.flex_shrink.to_f64() - 0.0).abs() < 1e-4);

        // 6. All 4 InputGroupButtonSize values override base button metrics cleanly.
        let [btn_base, btn_var, _] = button_variants(ButtonVariant::Ghost, ButtonSize::Default);
        for (size, exp_h, square) in [
            (InputGroupButtonSize::Xs, 24.0, false),
            (InputGroupButtonSize::Sm, 32.0, false),
            (InputGroupButtonSize::IconXs, 24.0, true),
            (InputGroupButtonSize::IconSm, 32.0, true),
        ] {
            let [ig_base, ig_size] = input_group_button_variants(size);
            let btn_set = Compose::run(
                ComposeInput::new()
                    .with_recipe(btn_base)
                    .with_recipe(btn_var)
                    .with_recipe(ig_base)
                    .with_recipe(ig_size),
            )
            .unwrap();
            let mut facts = NodeFacts::new("button").with_attr("data-size", size.as_str());
            for sheet in [btn_base, btn_var, ig_base, ig_size] {
                facts = attach(facts, sheet);
            }
            let style = Resolve::run_with_written(ResolveInput::new(
                btn_set,
                &Facts::standalone(facts),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("input group button")
            .style;
            assert!((size_px(style.layout.height) - exp_h).abs() < 0.05);
            if square {
                assert!((size_px(style.layout.width) - exp_h).abs() < 0.05);
            }
        }
    }

    #[test]
    fn input_group_disabled_scoping_and_single_pass_opacity_matrix() {
        let light_env = themed_env(Theme::light());
        let dark_tokens_light_scheme = themed_env(Theme::dark());
        let mut dark_env = themed_env(Theme::dark());
        dark_env.color_scheme = ColorSchemePref::Dark;
        let group_set =
            Compose::run(ComposeInput::new().with_recipe(input_group_recipe())).unwrap();
        let group_desc = group_set.descendant_component_sheets();
        let ctrl_set = Compose::run(
            ComposeInput::new()
                .with_recipe(input_recipe())
                .with_recipe(input_group_input_recipe()),
        )
        .unwrap();
        let [addon_base, addon_align] = input_group_addon_variants(InputGroupAddonAlign::InlineEnd);
        let addon_set = Compose::run(
            ComposeInput::new()
                .with_recipe(addon_base)
                .with_recipe(addon_align),
        )
        .unwrap();
        let [btn_base, btn_var, _] = button_variants(ButtonVariant::Ghost, ButtonSize::Default);
        let [ig_btn_base, ig_btn_size] = input_group_button_variants(InputGroupButtonSize::Xs);
        let btn_set = Compose::run(
            ComposeInput::new()
                .with_recipe(btn_base)
                .with_recipe(btn_var)
                .with_recipe(ig_btn_base)
                .with_recipe(ig_btn_size),
        )
        .unwrap();

        let attach_btn = |mut facts: NodeFacts| {
            for sheet in [btn_base, btn_var, ig_btn_base, ig_btn_size] {
                facts = attach(facts, sheet);
            }
            facts
        };

        // Case A: enabled InputGroupInput + disabled InputGroupButton must NOT dim the whole InputGroup
        // or InputGroupInput; only the disabled button dims to 0.5.
        {
            let mut tree = ElementTree::new();
            let grp = tree
                .add_node(
                    None,
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "input-group"),
                        input_group_recipe(),
                    ),
                )
                .unwrap();
            let inp = tree
                .add_node(
                    Some(grp),
                    attach(
                        attach(
                            NodeFacts::new("text-input")
                                .with_attr("data-slot", "input-group-control"),
                            input_recipe(),
                        ),
                        input_group_input_recipe(),
                    ),
                )
                .unwrap();
            let addon = tree
                .add_node(
                    Some(grp),
                    attach(
                        attach(
                            NodeFacts::new("view")
                                .with_attr("data-slot", "input-group-addon")
                                .with_attr("data-align", "inline-end"),
                            addon_base,
                        ),
                        addon_align,
                    ),
                )
                .unwrap();
            let btn = tree
                .add_node(
                    Some(addon),
                    attach_btn(
                        NodeFacts::new("button")
                            .with_attr("data-slot", "button")
                            .with_states(PseudoStateFlags::DISABLED),
                    ),
                )
                .unwrap();
            let tree = Arc::new(tree);

            let grp_style = Resolve::run_with_written(ResolveInput::new(
                group_set,
                &Facts::in_tree(Arc::clone(&tree), grp),
                &Inherited::root(&light_env),
                &light_env,
                ThemeGeneration::INITIAL,
            ))
            .expect("case A group")
            .style;
            assert!(
                (grp_style.paint.opacity.to_f64() - 1.0).abs() < 0.01,
                "disabled InputGroupButton alone must not dim enclosing InputGroup"
            );
            let inp_style = Resolve::run_with_written(
                ResolveInput::new(
                    ctrl_set,
                    &Facts::in_tree(Arc::clone(&tree), inp),
                    &Inherited::from_parent(&grp_style),
                    &light_env,
                    ThemeGeneration::INITIAL,
                )
                .with_ancestor_components(&group_desc),
            )
            .expect("case A input")
            .style;
            assert!((inp_style.paint.opacity.to_f64() - 1.0).abs() < 0.01);
            let btn_style = Resolve::run_with_written(
                ResolveInput::new(
                    btn_set,
                    &Facts::in_tree(tree, btn),
                    &Inherited::from_parent(&grp_style),
                    &light_env,
                    ThemeGeneration::INITIAL,
                )
                .with_ancestor_components(&group_desc),
            )
            .expect("case A button")
            .style;
            assert!(
                (btn_style.paint.opacity.to_f64() - 0.5).abs() < 0.01,
                "disabled InputGroupButton inside active InputGroup must dim itself to 0.5"
            );
        }

        // Case B & C (Light + Dark): when InputGroup is dimmed via either `data-disabled=""`
        // OR `:disabled` on `input-group-control`, InputGroup owns the single 0.5 opacity layer and
        // dimmed background, while InputGroupInput, InputGroupAddon, and disabled/aria-disabled
        // InputGroupButton all remain at opacity 1.0 (no 0.25 compounding or nested layer).
        for (env_name, env) in [("light", &light_env), ("dark", &dark_env)] {
            let mut idle_tree = ElementTree::new();
            let idle_grp = idle_tree
                .add_node(
                    None,
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "input-group"),
                        input_group_recipe(),
                    ),
                )
                .unwrap();
            let idle_bg = Resolve::run_with_written(ResolveInput::new(
                group_set,
                &Facts::in_tree(Arc::new(idle_tree), idle_grp),
                &Inherited::root(env),
                env,
                ThemeGeneration::INITIAL,
            ))
            .expect("idle group")
            .style
            .paint
            .background_color;

            if env_name == "dark" {
                assert!(
                    idle_bg.0[3] > 0,
                    "dark idle InputGroup must activate dark:bg-input/30 (got transparent {idle_bg:?})"
                );
            }

            for (case_name, group_data_disabled, ctrl_disabled) in [
                ("group_data_disabled_empty", Some(""), false),
                ("group_data_disabled_true", Some("true"), false),
                ("group_and_ctrl_disabled", Some(""), true),
                ("ctrl_disabled_only", None, true),
            ] {
                let mut tree = ElementTree::new();
                let mut grp_facts = attach(
                    NodeFacts::new("view").with_attr("data-slot", "input-group"),
                    input_group_recipe(),
                );
                if let Some(attr_val) = group_data_disabled {
                    grp_facts = grp_facts.with_attr("data-disabled", attr_val);
                }
                let grp = tree.add_node(None, grp_facts).unwrap();
                let mut inp_facts = attach(
                    attach(
                        NodeFacts::new("text-input").with_attr("data-slot", "input-group-control"),
                        input_recipe(),
                    ),
                    input_group_input_recipe(),
                );
                if ctrl_disabled {
                    inp_facts = inp_facts.with_states(PseudoStateFlags::DISABLED);
                }
                let inp = tree.add_node(Some(grp), inp_facts).unwrap();
                let addon = tree
                    .add_node(
                        Some(grp),
                        attach(
                            attach(
                                NodeFacts::new("view")
                                    .with_attr("data-slot", "input-group-addon")
                                    .with_attr("data-align", "inline-end"),
                                addon_base,
                            ),
                            addon_align,
                        ),
                    )
                    .unwrap();
                let dis_btn = tree
                    .add_node(
                        Some(addon),
                        attach_btn(
                            NodeFacts::new("button")
                                .with_attr("data-slot", "button")
                                .with_states(PseudoStateFlags::DISABLED),
                        ),
                    )
                    .unwrap();
                let pending_btn = tree
                    .add_node(
                        Some(addon),
                        attach_btn(
                            NodeFacts::new("button")
                                .with_attr("data-slot", "button")
                                .with_attr("aria-disabled", "true"),
                        ),
                    )
                    .unwrap();
                let tree = Arc::new(tree);

                let grp_style = Resolve::run_with_written(ResolveInput::new(
                    group_set,
                    &Facts::in_tree(Arc::clone(&tree), grp),
                    &Inherited::root(env),
                    env,
                    ThemeGeneration::INITIAL,
                ))
                .expect("dimmed group")
                .style;
                assert!(
                    (grp_style.paint.opacity.to_f64() - 0.5).abs() < 0.01,
                    "{env_name}/{case_name}: InputGroup must dim to 0.5"
                );
                assert_ne!(
                    grp_style.paint.background_color, idle_bg,
                    "{env_name}/{case_name}: dimmed InputGroup must tint background"
                );
                if env_name == "dark" {
                    let light_scheme_dim = Resolve::run_with_written(ResolveInput::new(
                        group_set,
                        &Facts::in_tree(Arc::clone(&tree), grp),
                        &Inherited::root(&dark_tokens_light_scheme),
                        &dark_tokens_light_scheme,
                        ThemeGeneration::INITIAL,
                    ))
                    .expect("dark tokens under light scheme")
                    .style
                    .paint
                    .background_color;
                    assert!(
                        grp_style.paint.background_color.0[3] > idle_bg.0[3],
                        "{case_name}: dark dimmed InputGroup (bg-input/80) must have higher alpha than dark idle (bg-input/30)"
                    );
                    assert_ne!(
                        grp_style.paint.background_color, light_scheme_dim,
                        "{case_name}: dark:*:bg-input/80 must override light bg-input/50 under ColorSchemePref::Dark"
                    );
                }

                for (child_name, set, id) in [
                    ("input", ctrl_set, inp),
                    ("addon", addon_set, addon),
                    ("disabled_button", btn_set, dis_btn),
                    ("aria_disabled_button", btn_set, pending_btn),
                ] {
                    let style = Resolve::run_with_written(
                        ResolveInput::new(
                            set,
                            &Facts::in_tree(Arc::clone(&tree), id),
                            &Inherited::from_parent(&grp_style),
                            env,
                            ThemeGeneration::INITIAL,
                        )
                        .with_ancestor_components(&group_desc),
                    )
                    .expect("child style")
                    .style;
                    assert!(
                        (style.paint.opacity.to_f64() - 1.0).abs() < 0.01,
                        "{env_name}/{case_name}/{child_name}: child inside dimmed InputGroup must keep opacity 1.0 (got {})",
                        style.paint.opacity.to_f64()
                    );
                    if child_name == "input" {
                        assert_eq!(
                            style.paint.background_color.0[3], 0,
                            "{env_name}/{case_name}: inner InputGroupInput must stay transparent so outer InputGroup owns the background"
                        );
                    }
                }
            }
        }
    }
}
