//! shadcn `--base ui-sdk`（nova 风格）的 `ToggleGroup` 与 `ToggleGroupItem` 皮肤部件与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/toggle-group.tsx` 与 `style-nova.css`：
//! - 全部单选/多选按下集合、文档序归整、`deselectable` 门控与 roving tab stop 委托给
//!   无样式 [`zenui_ui::ToggleGroup`] 与 [`zenui_ui::Toggle`]；
//! - 支持 `spacing == 0` 紧贴拼接模式：水平使用逻辑 `rounded-s-control`/`rounded-e-control`/`border-s-0`/
//!   `first:border-s`（LTR 与 RTL 自动镜像），垂直使用 `rounded-t-control`/`rounded-b-control`/`border-t-0`/
//!   `first:border-t`；`spacing > 0` 通过 `--gap` CSS 变量与 `gap-[calc(var(--spacing)*var(--gap))]`
//!   随主题 `--spacing` 刻度缩放；
//! - 规范行为类型（`ToggleGroupContext`、`ToggleGroupContextBuilder`、`ToggleGroupController`、
//!   `ToggleGroupOrientation`、`ToggleGroupValue`）仅由 `zenui::ui` 导出（ADR-0068）。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    BoolChange, BoolProp, Toggle as UiToggle, ToggleGroup as UiToggleGroup, ToggleGroupContext,
    ToggleGroupController,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

use crate::toggle::{ToggleSize, ToggleVariant, toggle_variants};

/// `ToggleGroup` 根容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn toggle_group_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/toggle-group flex w-fit flex-row items-center rounded-control gap-[calc(var(--spacing)*var(--gap))] data-[size=sm]:rounded-[min(var(--radius-md),10px)] data-vertical:flex-col data-vertical:items-stretch"
    )
}

/// `ToggleGroupItem` 的编译期 nova 附加配方表（叠加在 `toggle_variants` 之后；含 LTR/RTL 逻辑边去双边框）。
///
/// `spacing = 0` 拼接规则全部基于祖先 `group-data-[spacing=0]/toggle-group` 匹配，
/// 在 [`ToggleGroup`] 上声明 `spacing={0}` 即可生效，无需在每个 [`ToggleGroupItem`] 重复书写。
#[must_use]
pub fn toggle_group_item_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "shrink-0 focus:z-10 focus-visible:z-10 group-data-vertical/toggle-group:w-auto group-data-[spacing=0]/toggle-group:rounded-none group-data-[spacing=0]/toggle-group:px-2 group-data-[spacing=0]/toggle-group:has-[>[data-icon=inline-end]]:pe-1.5 group-data-[spacing=0]/toggle-group:has-[>[data-icon=inline-start]]:ps-1.5 group-data-horizontal/toggle-group:group-data-[spacing=0]/toggle-group:first:rounded-s-control group-data-horizontal/toggle-group:group-data-[spacing=0]/toggle-group:last:rounded-e-control group-data-horizontal/toggle-group:group-data-[spacing=0]/toggle-group:group-data-[size=sm]/toggle-group:first:rounded-s-[min(var(--radius-md),10px)] group-data-horizontal/toggle-group:group-data-[spacing=0]/toggle-group:group-data-[size=sm]/toggle-group:last:rounded-e-[min(var(--radius-md),10px)] group-data-vertical/toggle-group:group-data-[spacing=0]/toggle-group:first:rounded-t-control group-data-vertical/toggle-group:group-data-[spacing=0]/toggle-group:last:rounded-b-control group-data-vertical/toggle-group:group-data-[spacing=0]/toggle-group:group-data-[size=sm]/toggle-group:first:rounded-t-[min(var(--radius-md),10px)] group-data-vertical/toggle-group:group-data-[spacing=0]/toggle-group:group-data-[size=sm]/toggle-group:last:rounded-b-[min(var(--radius-md),10px)] group-data-horizontal/toggle-group:group-data-[spacing=0]/toggle-group:data-[variant=outline]:border-s-0 group-data-horizontal/toggle-group:group-data-[spacing=0]/toggle-group:data-[variant=outline]:first:border-s group-data-vertical/toggle-group:group-data-[spacing=0]/toggle-group:data-[variant=outline]:border-t-0 group-data-vertical/toggle-group:group-data-[spacing=0]/toggle-group:data-[variant=outline]:first:border-t"
    )
}

/// 组级皮肤参数值对象：在调用点集中定义 `variant`、`size`、`spacing` 后显式传给 [`ToggleGroup`] 与各
/// [`ToggleGroupItem`]（遵循 ADR-0066，不引入隐式线程上下文）。
///
/// 若仅在 [`ToggleGroup`] 上设置 `spacing={0}`，拼接圆角与去双边框仍经 CSS `group-data-[spacing=0]/toggle-group`
/// 自动生效；`variant`/`size` 则由传入子项的 `style_config` 或同名 props 显式决定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToggleGroupStyle {
    /// 组内成员默认视觉变体。
    pub variant: ToggleVariant,
    /// 组内成员默认尺寸档位。
    pub size: ToggleSize,
    /// 成员间距刻度（`0` 为紧贴分段拼接，默认 `2` = `8px`）。
    pub spacing: u16,
}

impl Default for ToggleGroupStyle {
    fn default() -> Self {
        Self {
            variant: ToggleVariant::Default,
            size: ToggleSize::Default,
            spacing: 2,
        }
    }
}

impl ToggleGroupStyle {
    /// 默认风格（`Default` 变体、`Default` 尺寸、`spacing = 2`）。
    pub const fn new() -> Self {
        Self {
            variant: ToggleVariant::Default,
            size: ToggleSize::Default,
            spacing: 2,
        }
    }

    /// 设置变体。
    #[must_use]
    pub const fn variant(mut self, variant: ToggleVariant) -> Self {
        self.variant = variant;
        self
    }

    /// 设置尺寸。
    #[must_use]
    pub const fn size(mut self, size: ToggleSize) -> Self {
        self.size = size;
        self
    }

    /// 设置间距刻度（`0` 开启拼接模式）。
    #[must_use]
    pub const fn spacing(mut self, spacing: u16) -> Self {
        self.spacing = spacing;
        self
    }
}

/// shadcn nova 皮肤的 `ToggleGroup` 容器。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn ToggleGroup(
    context: ToggleGroupContext,
    #[optional] style_config: Option<ToggleGroupStyle>,
    #[optional] variant: Option<ToggleVariant>,
    #[optional] size: Option<ToggleSize>,
    #[optional] spacing: Option<u16>,
    #[optional] controller: Option<ToggleGroupController>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let base_style = style_config.unwrap_or_default();
    let resolved_variant = variant.unwrap_or(base_style.variant);
    let resolved_size = size.unwrap_or(base_style.size);
    let resolved_spacing = spacing.unwrap_or(base_style.spacing);

    let skin = PartContext::new()
        .attr(attr("data-slot", "toggle-group"))
        .attr(attr("data-variant", resolved_variant.as_str()))
        .attr(attr("data-size", resolved_size.as_str()))
        .attr(attr("data-spacing", u32::from(resolved_spacing)))
        .css_style("--gap", resolved_spacing.to_string())
        .sheet(toggle_group_recipe())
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
        <UiToggleGroup
            context={context}
            controller={controller}
            render={composed_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `ToggleGroupItem` 切换组成员。
///
/// `spacing` 与 `style_config.spacing` 只作为 `data-spacing` 透传标注，实际拼接圆角与去双边框由祖先
/// [`ToggleGroup`] 的 `spacing`（`group-data-[spacing=0]/toggle-group`）与 `--gap` 控制。
#[allow(
    clippy::too_many_arguments,
    reason = "component props are passed as named builder fields via view!"
)]
#[component(root = ::zenui_runtime)]
pub fn ToggleGroupItem(
    context: ToggleGroupContext,
    value: impl Into<String>,
    #[optional] style_config: Option<ToggleGroupStyle>,
    #[optional] variant: Option<ToggleVariant>,
    #[optional] size: Option<ToggleSize>,
    #[optional] spacing: Option<u16>,
    #[optional] disabled: BoolProp,
    #[optional] on_pressed_change: Option<BoolChange>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let base_style = style_config.unwrap_or_default();
    let resolved_variant = variant.unwrap_or(base_style.variant);
    let resolved_size = size.unwrap_or(base_style.size);
    let resolved_spacing = spacing.unwrap_or(base_style.spacing);
    let [t_base, t_var, t_size] = toggle_variants(resolved_variant, resolved_size);

    let skin = PartContext::new()
        .attr(attr("data-slot", "toggle-group-item"))
        .attr(attr("data-variant", resolved_variant.as_str()))
        .attr(attr("data-size", resolved_size.as_str()))
        .attr(attr("data-spacing", u32::from(resolved_spacing)))
        .sheet(t_base)
        .sheet(t_var)
        .sheet(t_size)
        .sheet(toggle_group_item_recipe())
        .class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = skin.merge(base_part);
            view! { root = ::zenui_runtime; <button part={merged} /> }
        }),
    };

    let value: String = value.into();
    view! {
        root = ::zenui_runtime;
        <UiToggle
            group={context}
            value={value}
            disabled={disabled}
            on_pressed_change={on_pressed_change}
            render={composed_render}
            children={children}
        />
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CascadeDirection, Compose, ComposeInput, ElementTree, Environment, Facts, Inherited,
        LengthPercentage, NodeFacts, Resolve, ResolveInput, Sheet, ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use crate::toggle::{ToggleSize, ToggleVariant, toggle_variants};

    use super::{toggle_group_item_recipe, toggle_group_recipe};

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    fn lp_px(value: LengthPercentage) -> f64 {
        match value {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px length, got {other:?}"),
        }
    }

    #[test]
    fn toggle_group_spacing_zero_flattens_inner_seams_in_ltr_and_rtl() {
        assert!(toggle_group_recipe().is_compiled());
        assert!(toggle_group_item_recipe().is_compiled());

        let theme = Theme::light();
        let group_set =
            Compose::run(ComposeInput::new().with_recipe(toggle_group_recipe())).unwrap();
        let [b, v, s] = toggle_variants(ToggleVariant::Outline, ToggleSize::Default);
        let item_set = Compose::run(
            ComposeInput::new()
                .with_recipe(b)
                .with_recipe(v)
                .with_recipe(s)
                .with_recipe(toggle_group_item_recipe()),
        )
        .unwrap();

        for dir in [CascadeDirection::Ltr, CascadeDirection::Rtl] {
            let mut env = Environment::new();
            env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
            env.direction = dir;

            let mut tree = ElementTree::new();
            let mut g_facts = attach(
                NodeFacts::new("view")
                    .with_attr("role", "group")
                    .with_attr("data-slot", "toggle-group")
                    .with_attr("data-spacing", "0")
                    .with_attr("data-orientation", "horizontal")
                    .with_attr("data-horizontal", ""),
                toggle_group_recipe(),
            );
            g_facts.direction = Some(dir);
            let group = tree.add_node(None, g_facts).unwrap();

            let mut item_ids = Vec::new();
            for _ in 0..3 {
                // 刻意不在子项上重复 data-spacing="0"，验证仅在父组声明 spacing=0 即自动拼接。
                let mut f = NodeFacts::new("button")
                    .with_attr("data-slot", "toggle-group-item")
                    .with_attr("data-variant", "outline")
                    .with_attr("data-size", "default")
                    .with_attr("data-spacing", "2");
                f = attach(
                    attach(attach(attach(f, b), v), s),
                    toggle_group_item_recipe(),
                );
                f.direction = Some(dir);
                item_ids.push(tree.add_node(Some(group), f).unwrap());
            }

            let tree = Arc::new(tree);
            let group_style = Resolve::run_with_written(ResolveInput::new(
                group_set,
                &Facts::in_tree(Arc::clone(&tree), group),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("group")
            .style;

            let styles: Vec<_> = item_ids
                .iter()
                .map(|&id| {
                    Resolve::run_with_written(ResolveInput::new(
                        item_set,
                        &Facts::in_tree(Arc::clone(&tree), id),
                        &Inherited::from_parent(&group_style),
                        &env,
                        ThemeGeneration::INITIAL,
                    ))
                    .expect("item")
                    .style
                })
                .collect();

            // 中间项四角圆角为 0，起始侧边框为 0。
            assert!(lp_px(styles[1].paint.border_radius.top_left).abs() < 0.01);
            assert!(lp_px(styles[1].paint.border_radius.top_right).abs() < 0.01);
            match dir {
                CascadeDirection::Ltr => {
                    assert!((styles[0].layout.border_width.left.to_f64_px() - 1.0).abs() < 0.05);
                    assert!(styles[1].layout.border_width.left.to_f64_px().abs() < 0.01);
                    assert!(lp_px(styles[0].paint.border_radius.top_left) > 4.0);
                    assert!(lp_px(styles[2].paint.border_radius.top_right) > 4.0);
                }
                CascadeDirection::Rtl => {
                    assert!((styles[0].layout.border_width.right.to_f64_px() - 1.0).abs() < 0.05);
                    assert!(styles[1].layout.border_width.right.to_f64_px().abs() < 0.01);
                    assert!(lp_px(styles[0].paint.border_radius.top_right) > 4.0);
                    assert!(lp_px(styles[2].paint.border_radius.top_left) > 4.0);
                }
            }
        }

        // 垂直拼接组 + Sm 尺寸：子项必须解析 w-auto 响应 items-stretch，且首项顶圆角与容器 Sm 圆角一致。
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let [sb, sv, ss] = toggle_variants(ToggleVariant::Outline, ToggleSize::Sm);
        let sm_item_set = Compose::run(
            ComposeInput::new()
                .with_recipe(sb)
                .with_recipe(sv)
                .with_recipe(ss)
                .with_recipe(toggle_group_item_recipe()),
        )
        .unwrap();
        let mut vtree = ElementTree::new();
        let vgroup = vtree
            .add_node(
                None,
                attach(
                    NodeFacts::new("view")
                        .with_attr("role", "group")
                        .with_attr("data-slot", "toggle-group")
                        .with_attr("data-size", "sm")
                        .with_attr("data-spacing", "0")
                        .with_attr("data-orientation", "vertical")
                        .with_attr("data-vertical", ""),
                    toggle_group_recipe(),
                ),
            )
            .unwrap();
        let vfirst = vtree
            .add_node(
                Some(vgroup),
                attach(
                    attach(
                        attach(
                            attach(
                                NodeFacts::new("button")
                                    .with_attr("data-slot", "toggle-group-item")
                                    .with_attr("data-variant", "outline")
                                    .with_attr("data-size", "sm"),
                                sb,
                            ),
                            sv,
                        ),
                        ss,
                    ),
                    toggle_group_item_recipe(),
                ),
            )
            .unwrap();
        let vtree = Arc::new(vtree);
        let vgroup_style = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::in_tree(Arc::clone(&vtree), vgroup),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("vgroup")
        .style;
        let vfirst_style = Resolve::run_with_written(ResolveInput::new(
            sm_item_set,
            &Facts::in_tree(Arc::clone(&vtree), vfirst),
            &Inherited::from_parent(&vgroup_style),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("vfirst")
        .style;
        assert_eq!(
            vfirst_style.layout.width,
            zenui_style::cascade::SizeValue::Auto,
            "vertical ToggleGroupItem must resolve w-auto so items-stretch equalizes widths"
        );
        assert!(
            (lp_px(vfirst_style.paint.border_radius.top_left)
                - lp_px(vgroup_style.paint.border_radius.top_left))
            .abs()
                < 0.05,
            "ToggleSize::Sm spacing=0 first item outer radius must match ToggleGroup container radius"
        );
    }
}
