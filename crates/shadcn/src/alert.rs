//! shadcn `--base ui-sdk`（nova 风格）的 `Alert` 皮肤部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/alert.tsx` 与 `style-nova.css`：
//! - 导出部件：`Alert`、`AlertTitle`、`AlertDescription`、`AlertAction`；
//! - `Alert` 默认发布 `role="alert"`（立即播报实时区域，UIA 映射 `ControlType::Pane` +
//!   `LiveRegion::Assertive`）、`data-slot="alert"` 与 `data-variant="default" | "destructive"`；
//! - 带直接子 `<icon>` 时通过 `has-[>icon]:grid-cols-[auto_1fr]`、`*:[icon]:row-span-2` 与
//!   `group-has-[>icon]/alert:col-start-2` 自动形成左图标右标题/描述双列网格；
//! - 带 `<AlertAction>` 时通过直接子代 `has-[>[data-slot=alert-action]]:pe-18` 与 `absolute top-2 end-2`
//!   在逻辑尾侧为动作区留白并对齐（LTR 与 RTL 自动镜像）。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::Role;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr, semantic_role};

/// shadcn `Alert` 的 2 种视觉变体（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlertVariant {
    /// 默认警报：卡片表面与常规前景文字。
    #[default]
    Default,
    /// 破坏性警报：危险色文字/图标与 90% 危险色描述文本。
    Destructive,
}

impl AlertVariant {
    /// 全部 2 种变体（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 2] = [Self::Default, Self::Destructive];

    /// 写入 `data-variant` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Destructive => "destructive",
        }
    }
}

fn alert_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/alert relative w-full grid gap-0.5 rounded-lg border border-border px-2.5 py-2 text-start text-sm has-[>[data-slot=alert-action]]:pe-18 has-[>icon]:grid-cols-[auto_1fr] has-[>icon]:gap-x-2 *:[icon]:row-span-2 *:[icon]:translate-y-0.5 *:[icon]:text-current *:[icon:not([class*='size-'])]:size-4"
    )
}

fn alert_variant_sheet(variant: AlertVariant) -> &'static Sheet {
    match variant {
        AlertVariant::Default => recipe!(
            root = ::zenui_runtime;
            "bg-card text-card-foreground"
        ),
        AlertVariant::Destructive => recipe!(
            root = ::zenui_runtime;
            "text-destructive bg-card *:data-[slot=alert-description]:text-destructive/90 *:[icon]:text-current"
        ),
    }
}

/// 返回 `Alert` 的两张有序编译期 nova 配方表 `[base, variant]`（`Origin::Components`）。
#[must_use]
pub fn alert_variants(variant: AlertVariant) -> [&'static Sheet; 2] {
    [alert_base_sheet(), alert_variant_sheet(variant)]
}

/// `AlertTitle` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn alert_title_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "font-medium group-has-[>icon]/alert:col-start-2 [&_[role=link]]:underline [&_[role=link]]:underline-offset-3 [&_[role=link]]:hover:text-foreground"
    )
}

/// `AlertDescription` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn alert_description_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-muted-foreground text-sm text-balance md:text-pretty group-has-[>icon]/alert:col-start-2 [&_text:not(:last-child)]:mb-4 [&_[role=link]]:underline [&_[role=link]]:underline-offset-3 [&_[role=link]]:hover:text-foreground"
    )
}

/// `AlertAction` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn alert_action_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "absolute top-2 end-2"
    )
}

/// shadcn nova 皮肤的 `Alert` 根部件（默认携带 `role="alert"` 实时区域语义）。
#[component(root = ::zenui_runtime)]
pub fn Alert(
    #[optional] variant: AlertVariant,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let [base, var_sheet] = alert_variants(variant);
    let mut part = PartContext::new()
        .attr(semantic_role(Role::Alert))
        .attr(attr("data-slot", "alert"))
        .attr(attr("data-variant", variant.as_str()))
        .sheet(base)
        .sheet(var_sheet)
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `AlertTitle` 部件。
#[component(root = ::zenui_runtime)]
pub fn AlertTitle(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "alert-title"))
        .sheet(alert_title_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `AlertDescription` 部件。
#[component(root = ::zenui_runtime)]
pub fn AlertDescription(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "alert-description"))
        .sheet(alert_description_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `AlertAction` 部件（定位在警报逻辑尾侧顶部）。
#[component(root = ::zenui_runtime)]
pub fn AlertAction(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "alert-action"))
        .sheet(alert_action_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        CascadeDirection, Compose, ComposeInput, DisplayVal, ElementTree, Environment, Facts,
        Inherited, LengthPercentage, LengthPercentageOrAuto, NodeFacts, PseudoStateFlags, Resolve,
        ResolveInput, SizeValue, TextDecorationLineFlags, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        AlertVariant, alert_action_recipe, alert_description_recipe, alert_title_recipe,
        alert_variants,
    };

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn lp_px(value: LengthPercentage) -> f64 {
        match value {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px length, got {other:?}"),
        }
    }

    #[test]
    fn all_alert_recipes_compile_and_reserve_logical_action_padding() {
        for variant in AlertVariant::ALL {
            for sheet in alert_variants(variant) {
                assert!(sheet.is_compiled());
            }
        }
        assert!(alert_title_recipe().is_compiled());
        assert!(alert_description_recipe().is_compiled());
        assert!(alert_action_recipe().is_compiled());

        let [base, var_sheet] = alert_variants(AlertVariant::Destructive);
        let set =
            Compose::run(ComposeInput::new().with_recipe(base).with_recipe(var_sheet)).unwrap();

        for (dir, expected_left, expected_right) in [
            (CascadeDirection::Ltr, 10.0, 72.0),
            (CascadeDirection::Rtl, 72.0, 10.0),
        ] {
            let mut env = themed_env(Theme::light());
            env.direction = dir;
            let mut tree = ElementTree::new();
            let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
            let mut alert_facts = NodeFacts::new("view")
                .with_attr("role", "alert")
                .with_attr("data-slot", "alert")
                .with_attr("data-variant", "destructive");
            alert_facts.direction = Some(dir);
            for &tok in base
                .tokens()
                .unwrap_or(&[])
                .iter()
                .chain(var_sheet.tokens().unwrap_or(&[]))
            {
                alert_facts = alert_facts.with_class(tok);
            }
            let alert_id = tree.add_node(Some(root_id), alert_facts).expect("alert");
            let _icon_id = tree
                .add_node(Some(alert_id), NodeFacts::new("icon"))
                .expect("icon");
            let _action_id = tree
                .add_node(
                    Some(alert_id),
                    NodeFacts::new("view").with_attr("data-slot", "alert-action"),
                )
                .expect("action");
            let tree = Arc::new(tree);

            let resolved = Resolve::run_with_written(ResolveInput::new(
                set,
                &Facts::in_tree(Arc::clone(&tree), alert_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve alert")
            .style;
            assert_eq!(resolved.layout.display, DisplayVal::Grid);
            let expected_border = Theme::light().color(ColorToken::Border).expect("border");
            assert_eq!(
                resolved.paint.border_color.top.0, expected_border,
                "destructive alert border must stay var(--border), not currentColor"
            );
            assert!(
                (lp_px(resolved.layout.padding.left) - expected_left).abs() < 0.05
                    && (lp_px(resolved.layout.padding.right) - expected_right).abs() < 0.05,
                "{dir:?} alert with AlertAction must apply pe-18 (72px) on inline-end, got {:?}",
                resolved.layout.padding
            );
        }
    }

    #[test]
    fn alert_icon_sizing_paragraph_spacing_and_link_hover_resolve() {
        let env = themed_env(Theme::light());
        let [base, var_sheet] = alert_variants(AlertVariant::Default);
        let alert_set =
            Compose::run(ComposeInput::new().with_recipe(base).with_recipe(var_sheet)).unwrap();
        let desc_set =
            Compose::run(ComposeInput::new().with_recipe(alert_description_recipe())).unwrap();
        let caller_size6 = zenui_macro::recipe!(root = ::zenui_runtime; "size-6");
        let sized_icon_set = Compose::run(
            ComposeInput::new()
                .with_recipe(base)
                .with_caller(caller_size6),
        )
        .unwrap();

        let mut tree = ElementTree::new();
        let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
        let mut alert_facts = NodeFacts::new("view")
            .with_attr("role", "alert")
            .with_attr("data-slot", "alert")
            .with_attr("data-variant", "default");
        for &tok in base
            .tokens()
            .unwrap_or(&[])
            .iter()
            .chain(var_sheet.tokens().unwrap_or(&[]))
        {
            alert_facts = alert_facts.with_class(tok);
        }
        let alert_id = tree.add_node(Some(root_id), alert_facts).expect("alert");
        let default_icon = tree
            .add_node(Some(alert_id), NodeFacts::new("icon"))
            .expect("default icon");
        let explicit_icon = tree
            .add_node(Some(alert_id), NodeFacts::new("icon").with_class("size-6"))
            .expect("explicit icon");

        let mut desc_facts = NodeFacts::new("view").with_attr("data-slot", "alert-description");
        for &tok in alert_description_recipe().tokens().unwrap_or(&[]) {
            desc_facts = desc_facts.with_class(tok);
        }
        let desc_id = tree.add_node(Some(alert_id), desc_facts).expect("desc");
        let first_p = tree
            .add_node(Some(desc_id), NodeFacts::new("text"))
            .expect("first p");
        let link_p = tree
            .add_node(
                Some(desc_id),
                NodeFacts::new("text")
                    .with_attr("role", "link")
                    .with_states(PseudoStateFlags::HOVER),
            )
            .expect("link p");
        let tree = Arc::new(tree);

        let alert_style = Resolve::run_with_written(ResolveInput::new(
            alert_set,
            &Facts::in_tree(Arc::clone(&tree), alert_id),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("alert")
        .style;
        let alert_inherited = Inherited::from_parent(&alert_style);

        let default_icon_style = Resolve::run_with_written(ResolveInput::new(
            alert_set,
            &Facts::in_tree(Arc::clone(&tree), default_icon),
            &alert_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("default icon")
        .style;
        let size_px = |v: SizeValue| match v {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px size, got {other:?}"),
        };
        assert!((size_px(default_icon_style.layout.width) - 16.0).abs() < 0.05);

        let explicit_icon_style = Resolve::run_with_written(ResolveInput::new(
            sized_icon_set,
            &Facts::in_tree(Arc::clone(&tree), explicit_icon),
            &alert_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("explicit icon")
        .style;
        assert!((size_px(explicit_icon_style.layout.width) - 24.0).abs() < 0.05);

        let desc_style = Resolve::run_with_written(ResolveInput::new(
            desc_set,
            &Facts::in_tree(Arc::clone(&tree), desc_id),
            &alert_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("desc")
        .style;
        assert_eq!(
            desc_style
                .grid
                .as_deref()
                .map(|g| g.column_start_typed.clone()),
            Some(zenui_style::cascade::GridLinePlacement::Line(2)),
            "AlertDescription must align to column 2 when Alert has a leading icon"
        );
        let desc_inherited = Inherited::from_parent(&desc_style);

        let first_p_style = Resolve::run_with_written(ResolveInput::new(
            desc_set,
            &Facts::in_tree(Arc::clone(&tree), first_p),
            &desc_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("first p")
        .style;
        assert!(
            matches!(first_p_style.layout.margin.bottom, LengthPercentageOrAuto::Value(LengthPercentage::Px(px)) if (px.to_f64_px() - 16.0).abs() < 0.05),
            "first text child in AlertDescription must apply mb-4 (16px), got {:?}",
            first_p_style.layout.margin.bottom
        );

        let link_p_style = Resolve::run_with_written(ResolveInput::new(
            desc_set,
            &Facts::in_tree(Arc::clone(&tree), link_p),
            &desc_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("link p")
        .style;
        assert!(
            matches!(link_p_style.layout.margin.bottom, LengthPercentageOrAuto::Value(LengthPercentage::Px(px)) if px.to_f64_px().abs() < 0.05),
            "last text child in AlertDescription must keep 0px bottom margin"
        );
        assert!(
            link_p_style
                .text
                .text_decoration_line
                .contains(TextDecorationLineFlags::UNDERLINE)
        );
        assert_eq!(
            link_p_style.text.color.0,
            Theme::light().color(ColorToken::Foreground).expect("fg")
        );
    }
}
