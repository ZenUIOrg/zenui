//! shadcn `--base ui-sdk`（nova 风格）的 `Card` 皮肤部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/card.tsx` 与 `style-nova.css`：
//! - 全部 7 个结构部件：`Card`、`CardHeader`、`CardTitle`、`CardDescription`、
//!   `CardAction`、`CardContent`、`CardFooter`；
//! - `Card` 通过 CSS 自定义属性 `--card-spacing` 统一驱动默认（16px）与紧凑（`CardSize::Sm` 12px）
//!   两套间距，`border border-foreground/10` 在 `border-box` 内绘制 1px 描边（保持纯 SDF 快路径且不被
//!   紧贴父滚动容器裁切），`shrink-0` 防止在 `flex-col` 内被压扁；`has-[>[data-slot=card-footer]]:pb-0`、
//!   `has-[>image:first-child]:pt-0` 与 `*:[image:first-child]:rounded-t-xl` 仅匹配直接子代，避免嵌套卡片串扰；
//! - `CardHeader` 声明具名容器 `@container/card-header`，并通过直接子代 `has-[>[data-slot=card-action]]`
//!   与 `has-[>[data-slot=card-description]]` 自动切换双列网格与两行轨道；
//! - `CardFooter` 自带 `mt-auto`，在等高拉伸网格卡片内自动沉底不留底部空白缝；
//! - 全部部件支持 `class`（`Origin::Utilities` 覆写配方）、多态 `render` 与 `view!` 属性透传。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// shadcn `Card` 的尺寸档位（镜像 `data-size="default" | "sm"`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CardSize {
    /// 默认尺寸：`--card-spacing: 1rem`（16px），标题 `text-base`。
    #[default]
    Default,
    /// 紧凑尺寸：`--card-spacing: 0.75rem`（12px），标题随 `group-data-[size=sm]/card` 缩为 `text-sm`。
    Sm,
}

impl CardSize {
    /// 全部 2 种尺寸档位（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 2] = [Self::Default, Self::Sm];

    /// 写入 `data-size` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Sm => "sm",
        }
    }
}

/// `Card` 容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn card_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/card flex shrink-0 flex-col bg-card text-card-foreground gap-(--card-spacing) overflow-hidden rounded-xl border border-foreground/10 py-(--card-spacing) text-sm forced-colors:border-border [--card-spacing:--spacing(4)] has-[>[data-slot=card-footer]]:pb-0 has-[>image:first-child]:pt-0 data-[size=sm]:[--card-spacing:--spacing(3)] data-[size=sm]:has-[>[data-slot=card-footer]]:pb-0 *:[image:first-child]:rounded-t-xl *:[image:last-child]:rounded-b-xl"
    )
}

/// `CardHeader` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn card_header_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/card-header @container/card-header grid auto-rows-min items-start has-[>[data-slot=card-action]]:grid-cols-[1fr_auto] has-[>[data-slot=card-description]]:grid-rows-[auto_auto] gap-1 rounded-t-xl px-(--card-spacing) [.border-b]:pb-(--card-spacing) [.border-b]:border-border"
    )
}

/// `CardTitle` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn card_title_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-base leading-snug font-medium group-data-[size=sm]/card:text-sm"
    )
}

/// `CardDescription` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn card_description_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-muted-foreground text-sm"
    )
}

/// `CardAction` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn card_action_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "col-start-2 row-span-2 row-start-1 self-start justify-self-end"
    )
}

/// `CardContent` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn card_content_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "px-(--card-spacing)"
    )
}

/// `CardFooter` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn card_footer_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "mt-auto flex items-center bg-muted/50 rounded-b-xl border-t border-border p-(--card-spacing)"
    )
}

fn render_slot(
    slot: &'static str,
    sheet: &'static Sheet,
    extra_attr: Option<zenui_view::Attr>,
    class: ClassInput,
    render: Option<PartRenderer>,
    children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new().attr(attr("data-slot", slot));
    if let Some(extra) = extra_attr {
        part = part.attr(extra);
    }
    part = part.sheet(sheet).class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `Card` 根容器。
#[component(root = ::zenui_runtime)]
pub fn Card(
    #[optional] size: CardSize,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "card",
        card_recipe(),
        Some(attr("data-size", size.as_str())),
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `CardHeader` 部件。
#[component(root = ::zenui_runtime)]
pub fn CardHeader(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "card-header",
        card_header_recipe(),
        None,
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `CardTitle` 部件。
#[component(root = ::zenui_runtime)]
pub fn CardTitle(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "card-title",
        card_title_recipe(),
        None,
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `CardDescription` 部件。
#[component(root = ::zenui_runtime)]
pub fn CardDescription(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "card-description",
        card_description_recipe(),
        None,
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `CardAction` 部件（落在 `CardHeader` 右侧跨两行）。
#[component(root = ::zenui_runtime)]
pub fn CardAction(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "card-action",
        card_action_recipe(),
        None,
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `CardContent` 部件。
#[component(root = ::zenui_runtime)]
pub fn CardContent(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "card-content",
        card_content_recipe(),
        None,
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `CardFooter` 部件。
#[component(root = ::zenui_runtime)]
pub fn CardFooter(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "card-footer",
        card_footer_recipe(),
        None,
        class,
        render,
        children,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        Compose, ComposeInput, DisplayVal, ElementTree, Environment, Facts, ForcedColorsPref,
        Inherited, LengthPercentage, NodeFacts, Resolve, ResolveInput, Sheet, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        CardSize, card_action_recipe, card_content_recipe, card_description_recipe,
        card_footer_recipe, card_header_recipe, card_recipe, card_title_recipe,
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

    fn attach_recipe_classes(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn all_card_recipes_compile_into_valid_cascade_sheets() {
        for sheet in [
            card_recipe(),
            card_header_recipe(),
            card_title_recipe(),
            card_description_recipe(),
            card_action_recipe(),
            card_content_recipe(),
            card_footer_recipe(),
        ] {
            assert!(sheet.is_compiled(), "card recipe must be compiled");
        }
        assert_eq!(CardSize::ALL, [CardSize::Default, CardSize::Sm]);
        assert_eq!(CardSize::Default.as_str(), "default");
        assert_eq!(CardSize::Sm.as_str(), "sm");
    }

    #[test]
    fn card_spacing_and_title_scale_respond_to_data_size_and_footer() {
        let env = themed_env(Theme::light());
        for (size, expected_spacing, expected_title_px) in
            [(CardSize::Default, 16.0, 16.0), (CardSize::Sm, 12.0, 14.0)]
        {
            let mut tree = ElementTree::new();
            let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
            let card_facts = attach_recipe_classes(
                NodeFacts::new("view")
                    .with_attr("data-slot", "card")
                    .with_attr("data-size", size.as_str()),
                card_recipe(),
            );
            let card_id = tree.add_node(Some(root_id), card_facts).expect("card");
            let header_facts = attach_recipe_classes(
                NodeFacts::new("view")
                    .with_attr("data-slot", "card-header")
                    .with_class("border-b"),
                card_header_recipe(),
            );
            let header_id = tree.add_node(Some(card_id), header_facts).expect("header");
            let title_facts = attach_recipe_classes(
                NodeFacts::new("view").with_attr("data-slot", "card-title"),
                card_title_recipe(),
            );
            let title_id = tree.add_node(Some(header_id), title_facts).expect("title");
            let footer_facts = attach_recipe_classes(
                NodeFacts::new("view").with_attr("data-slot", "card-footer"),
                card_footer_recipe(),
            );
            let footer_id = tree.add_node(Some(card_id), footer_facts).expect("footer");
            let tree = Arc::new(tree);

            let card_set = Compose::run(ComposeInput::new().with_recipe(card_recipe())).unwrap();
            let card_out = Resolve::run_with_written(ResolveInput::new(
                card_set,
                &Facts::in_tree(Arc::clone(&tree), card_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve card");
            assert_eq!(card_out.style.layout.display, DisplayVal::Flex);
            assert!(
                (lp_px(card_out.style.layout.padding.top) - expected_spacing).abs() < 0.05,
                "{size:?} top padding must follow --card-spacing={expected_spacing}, got {:?}",
                card_out.style.layout.padding
            );
            assert!(
                lp_px(card_out.style.layout.padding.bottom).abs() < 0.05,
                "{size:?} with CardFooter must zero bottom padding via has-[>[data-slot=card-footer]]:pb-0"
            );

            let card_inherited = Inherited::from_parent(&card_out.style);
            let header_set =
                Compose::run(ComposeInput::new().with_recipe(card_header_recipe())).unwrap();
            let header_out = Resolve::run_with_written(ResolveInput::new(
                header_set,
                &Facts::in_tree(Arc::clone(&tree), header_id),
                &card_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve header");
            assert_eq!(header_out.style.layout.display, DisplayVal::Grid);
            assert!(
                (lp_px(header_out.style.layout.padding.bottom) - expected_spacing).abs() < 0.05,
                "{size:?} header with .border-b must apply [.border-b]:pb-(--card-spacing)"
            );
            let expected_border = Theme::light().color(ColorToken::Border).expect("border");
            assert_eq!(
                header_out.style.paint.border_color.bottom.0, expected_border,
                "{size:?} header with .border-b must resolve border-border instead of currentColor"
            );

            let footer_set =
                Compose::run(ComposeInput::new().with_recipe(card_footer_recipe())).unwrap();
            let footer_out = Resolve::run_with_written(ResolveInput::new(
                footer_set,
                &Facts::in_tree(Arc::clone(&tree), footer_id),
                &card_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve footer");
            assert_eq!(
                footer_out.style.paint.border_color.top.0, expected_border,
                "{size:?} footer border-t must resolve border-border instead of currentColor"
            );

            let header_inherited = Inherited::from_parent(&header_out.style);
            let title_set =
                Compose::run(ComposeInput::new().with_recipe(card_title_recipe())).unwrap();
            let title_out = Resolve::run_with_written(ResolveInput::new(
                title_set,
                &Facts::in_tree(Arc::clone(&tree), title_id),
                &header_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve title");
            assert!(
                (title_out.style.text.font_size.to_f64_px() - expected_title_px).abs() < 0.05,
                "{size:?} CardTitle font-size must be {expected_title_px}px, got {}",
                title_out.style.text.font_size.to_f64_px()
            );
        }
    }

    #[test]
    fn card_without_footer_cover_image_radii_and_forced_colors_border_resolve() {
        let env = themed_env(Theme::light());
        let card_set = Compose::run(ComposeInput::new().with_recipe(card_recipe())).unwrap();

        let mut tree = ElementTree::new();
        let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
        let card_facts = attach_recipe_classes(
            NodeFacts::new("view")
                .with_attr("data-slot", "card")
                .with_attr("data-size", CardSize::Default.as_str()),
            card_recipe(),
        );
        let card_id = tree.add_node(Some(root_id), card_facts).expect("card");
        let first_img = tree
            .add_node(Some(card_id), NodeFacts::new("image"))
            .expect("first image");
        let _body = tree
            .add_node(Some(card_id), NodeFacts::new("view"))
            .expect("body");
        let last_img = tree
            .add_node(Some(card_id), NodeFacts::new("image"))
            .expect("last image");
        let tree = Arc::new(tree);

        let card_out = Resolve::run_with_written(ResolveInput::new(
            card_set,
            &Facts::in_tree(Arc::clone(&tree), card_id),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve cover card")
        .style;
        assert!(
            lp_px(card_out.layout.padding.top).abs() < 0.05,
            "has-[>image:first-child]:pt-0 must zero top padding"
        );
        assert!(
            (lp_px(card_out.layout.padding.bottom) - 16.0).abs() < 0.05,
            "Card without CardFooter must preserve bottom --card-spacing (16px)"
        );
        assert!(
            (card_out.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05,
            "Card must paint an in-box 1px border instead of clipped outset ring-1"
        );
        assert!(
            card_out.paint.border_color.top.alpha() > 0,
            "Card border color must resolve non-transparent foreground/10"
        );
        assert_eq!(
            card_out.layout.flex_shrink.to_f32(),
            0.0,
            "Card must set shrink-0 so overflow-hidden does not collapse inside flex-col scrollports"
        );

        let card_inherited = Inherited::from_parent(&card_out);
        let first_style = Resolve::run_with_written(ResolveInput::new(
            card_set,
            &Facts::in_tree(Arc::clone(&tree), first_img),
            &card_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve first image")
        .style;
        assert!(lp_px(first_style.paint.border_radius.top_left) > 8.0);
        assert!(lp_px(first_style.paint.border_radius.top_right) > 8.0);

        let last_style = Resolve::run_with_written(ResolveInput::new(
            card_set,
            &Facts::in_tree(Arc::clone(&tree), last_img),
            &card_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve last image")
        .style;
        assert!(lp_px(last_style.paint.border_radius.bottom_left) > 8.0);
        assert!(lp_px(last_style.paint.border_radius.bottom_right) > 8.0);

        let mut hc_env = env.clone();
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_card = Resolve::run_with_written(ResolveInput::new(
            card_set,
            &Facts::in_tree(Arc::clone(&tree), card_id),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve hc card")
        .style;
        assert!(
            (hc_card.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05,
            "forced-colors Card must draw a 1px system border"
        );
    }

    #[test]
    fn nested_card_footer_does_not_zero_outer_card_padding_and_footer_pins_to_bottom() {
        let env = themed_env(Theme::light());
        let card_set = Compose::run(ComposeInput::new().with_recipe(card_recipe())).unwrap();
        let footer_set =
            Compose::run(ComposeInput::new().with_recipe(card_footer_recipe())).unwrap();

        let mut tree = ElementTree::new();
        let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
        let outer_card = tree
            .add_node(
                Some(root_id),
                attach_recipe_classes(
                    NodeFacts::new("view")
                        .with_attr("data-slot", "card")
                        .with_attr("data-size", "default"),
                    card_recipe(),
                ),
            )
            .expect("outer card");
        let outer_content = tree
            .add_node(
                Some(outer_card),
                attach_recipe_classes(
                    NodeFacts::new("view").with_attr("data-slot", "card-content"),
                    card_content_recipe(),
                ),
            )
            .expect("outer content");
        let inner_card = tree
            .add_node(
                Some(outer_content),
                attach_recipe_classes(
                    NodeFacts::new("view")
                        .with_attr("data-slot", "card")
                        .with_attr("data-size", "default"),
                    card_recipe(),
                ),
            )
            .expect("inner card");
        let inner_footer = tree
            .add_node(
                Some(inner_card),
                attach_recipe_classes(
                    NodeFacts::new("view").with_attr("data-slot", "card-footer"),
                    card_footer_recipe(),
                ),
            )
            .expect("inner footer");
        let tree = Arc::new(tree);

        let outer_style = Resolve::run_with_written(ResolveInput::new(
            card_set,
            &Facts::in_tree(Arc::clone(&tree), outer_card),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("outer card")
        .style;
        assert!(
            (lp_px(outer_style.layout.padding.bottom) - 16.0).abs() < 0.05,
            "outer Card without direct CardFooter must keep pb-4 (16px) even when nested Card has CardFooter"
        );

        let inner_style = Resolve::run_with_written(ResolveInput::new(
            card_set,
            &Facts::in_tree(Arc::clone(&tree), inner_card),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("inner card")
        .style;
        assert!(
            lp_px(inner_style.layout.padding.bottom).abs() < 0.05,
            "inner Card with direct CardFooter must zero bottom padding"
        );

        let footer_style = Resolve::run_with_written(ResolveInput::new(
            footer_set,
            &Facts::in_tree(Arc::clone(&tree), inner_footer),
            &Inherited::from_parent(&inner_style),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("inner footer")
        .style;
        assert_eq!(
            footer_style.layout.margin.top,
            zenui_style::cascade::LengthPercentageOrAuto::Auto,
            "CardFooter must use mt-auto so equal-height grid cards never leave a gap below the footer"
        );
    }
}
