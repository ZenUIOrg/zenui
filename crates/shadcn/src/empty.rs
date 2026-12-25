//! shadcn `--base ui-sdk`（nova 风格）的 `Empty` 6 部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/empty.tsx` 与 `style-nova.css`：
//! - 导出部件：`Empty`、`EmptyHeader`、`EmptyMedia`（`data-slot="empty-icon"`）、`EmptyTitle`、
//!   `EmptyDescription`、`EmptyContent` 以及 [`EmptyMediaVariant`]；
//! - `Empty` 默认采用居中虚线圆角布局，`[.border]:border-border` 确保调用方声明 `class="border"`
//!   时自动采用 `var(--border)` 语义边框色而非默认 `currentColor`；
//! - `EmptyMediaVariant::Icon` 提供 32×32 `bg-muted` 图标容器，高对比度下自动补 1px 系统边框；
//! - `EmptyDescription` 对直接子 `role="link"` 提供下划线与悬停主色交互。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// `EmptyMedia` 的 2 种视觉变体（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EmptyMediaVariant {
    /// 透明默认变体：承载自定义插画、头像组等自由媒体内容。
    #[default]
    Default,
    /// 柔和图标方徽：32×32 `bg-muted` 圆角容器，内置 16px 默认图标尺寸。
    Icon,
}

impl EmptyMediaVariant {
    /// 全部 2 种变体（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 2] = [Self::Default, Self::Icon];

    /// 写入 `data-variant` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Icon => "icon",
        }
    }
}

/// `Empty` 根容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn empty_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex w-full min-w-0 flex-1 flex-col items-center justify-center text-center text-balance gap-4 rounded-xl border-dashed [.border]:border-border p-6"
    )
}

/// `EmptyHeader` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn empty_header_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex max-w-sm flex-col items-center gap-2"
    )
}

fn empty_media_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex shrink-0 items-center justify-center mb-2 [&_icon]:pointer-events-none [&_icon]:shrink-0"
    )
}

fn empty_media_variant_sheet(variant: EmptyMediaVariant) -> &'static Sheet {
    match variant {
        EmptyMediaVariant::Default => recipe!(
            root = ::zenui_runtime;
            "bg-transparent"
        ),
        EmptyMediaVariant::Icon => recipe!(
            root = ::zenui_runtime;
            "bg-muted text-foreground flex size-8 shrink-0 items-center justify-center rounded-lg forced-colors:border forced-colors:border-border [&_icon:not([class*='size-'])]:size-4"
        ),
    }
}

/// 返回 `EmptyMedia` 的两张有序编译期 nova 配方表 `[base, variant]`（`Origin::Components`）。
#[must_use]
pub fn empty_media_variants(variant: EmptyMediaVariant) -> [&'static Sheet; 2] {
    [empty_media_base_sheet(), empty_media_variant_sheet(variant)]
}

/// `EmptyTitle` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn empty_title_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-sm font-medium tracking-tight"
    )
}

/// `EmptyDescription` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn empty_description_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-muted-foreground text-sm/relaxed [&>[role=link]]:underline [&>[role=link]]:underline-offset-4 [&>[role=link]]:hover:text-primary"
    )
}

/// `EmptyContent` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn empty_content_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex w-full max-w-sm min-w-0 flex-col items-center text-balance gap-2.5 text-sm"
    )
}

fn render_slot(
    slot: &'static str,
    sheet: &'static Sheet,
    class: ClassInput,
    render: Option<PartRenderer>,
    children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", slot))
        .sheet(sheet)
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `Empty` 空状态根容器。
#[component(root = ::zenui_runtime)]
pub fn Empty(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot("empty", empty_recipe(), class, render, children)
}

/// shadcn nova 皮肤的 `EmptyHeader` 头部部件。
#[component(root = ::zenui_runtime)]
pub fn EmptyHeader(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "empty-header",
        empty_header_recipe(),
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `EmptyMedia` 媒体/图标槽（发布 `data-slot="empty-icon"` 与 `data-variant`）。
#[component(root = ::zenui_runtime)]
pub fn EmptyMedia(
    #[optional] variant: EmptyMediaVariant,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let [base, var_sheet] = empty_media_variants(variant);
    let mut part = PartContext::new()
        .attr(attr("data-slot", "empty-icon"))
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

/// shadcn nova 皮肤的 `EmptyTitle` 标题部件。
#[component(root = ::zenui_runtime)]
pub fn EmptyTitle(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot("empty-title", empty_title_recipe(), class, render, children)
}

/// shadcn nova 皮肤的 `EmptyDescription` 描述部件。
#[component(root = ::zenui_runtime)]
pub fn EmptyDescription(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "empty-description",
        empty_description_recipe(),
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `EmptyContent` 行动区内容部件。
#[component(root = ::zenui_runtime)]
pub fn EmptyContent(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "empty-content",
        empty_content_recipe(),
        class,
        render,
        children,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        ColorRgba, Compose, ComposeInput, ElementTree, Environment, Facts, ForcedColorsPref,
        Inherited, LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet,
        SizeValue, TextDecorationLineFlags, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        EmptyMediaVariant, empty_content_recipe, empty_description_recipe, empty_header_recipe,
        empty_media_variants, empty_recipe, empty_title_recipe,
    };

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px size, got {other:?}"),
        }
    }

    #[test]
    fn empty_recipes_compile_and_resolve_bordered_surface_media_and_link_hover() {
        for sheet in [
            empty_recipe(),
            empty_header_recipe(),
            empty_title_recipe(),
            empty_description_recipe(),
            empty_content_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }
        for variant in EmptyMediaVariant::ALL {
            for sheet in empty_media_variants(variant) {
                assert!(sheet.is_compiled());
            }
        }

        let theme = Theme::light();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());

        // 带 .border 的 Empty 自动用 var(--border) 而不是 currentColor。
        let caller_border = zenui_macro::recipe!(root = ::zenui_runtime; "border");
        let empty_set = Compose::run(
            ComposeInput::new()
                .with_recipe(empty_recipe())
                .with_caller(caller_border),
        )
        .unwrap();
        let empty_out = Resolve::run_with_written(ResolveInput::new(
            empty_set,
            &Facts::standalone(
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "empty"),
                    empty_recipe(),
                )
                .with_class("border"),
            ),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("empty")
        .style;
        assert_eq!(
            empty_out.paint.border_color.top.0,
            theme.color(ColorToken::Border).expect("border")
        );

        // EmptyMedia::Default 透明，EmptyMedia::Icon 32×32 bg-muted，高对比补 1px 边框，子 icon 16px。
        let [base, def_var] = empty_media_variants(EmptyMediaVariant::Default);
        let def_set =
            Compose::run(ComposeInput::new().with_recipe(base).with_recipe(def_var)).unwrap();
        let def_out = Resolve::run_with_written(ResolveInput::new(
            def_set,
            &Facts::standalone(attach(
                attach(
                    NodeFacts::new("view")
                        .with_attr("data-slot", "empty-icon")
                        .with_attr("data-variant", "default"),
                    base,
                ),
                def_var,
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("default media")
        .style;
        assert_eq!(def_out.paint.background_color, ColorRgba::TRANSPARENT);

        let [base, icon_var] = empty_media_variants(EmptyMediaVariant::Icon);
        let icon_set =
            Compose::run(ComposeInput::new().with_recipe(base).with_recipe(icon_var)).unwrap();
        let mut tree = ElementTree::new();
        let root = tree.add_node(None, NodeFacts::new("view")).expect("root");
        let media_id = tree
            .add_node(
                Some(root),
                attach(
                    attach(
                        NodeFacts::new("view")
                            .with_attr("data-slot", "empty-icon")
                            .with_attr("data-variant", "icon"),
                        base,
                    ),
                    icon_var,
                ),
            )
            .expect("media");
        let icon_id = tree
            .add_node(Some(media_id), NodeFacts::new("icon"))
            .expect("icon");
        let desc_id = tree
            .add_node(
                Some(root),
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "empty-description"),
                    empty_description_recipe(),
                ),
            )
            .expect("desc");
        let link_id = tree
            .add_node(
                Some(desc_id),
                NodeFacts::new("text")
                    .with_attr("role", "link")
                    .with_states(PseudoStateFlags::HOVER),
            )
            .expect("link");
        let tree = Arc::new(tree);

        let icon_media_out = Resolve::run_with_written(ResolveInput::new(
            icon_set,
            &Facts::in_tree(Arc::clone(&tree), media_id),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("icon media")
        .style;
        assert!((size_px(icon_media_out.layout.width) - 32.0).abs() < 0.05);
        assert_eq!(
            icon_media_out.paint.background_color.0,
            theme.color(ColorToken::Muted).expect("muted")
        );

        let icon_desc = icon_set.descendant_component_sheets();
        let empty_child_set = Compose::run(ComposeInput::new()).unwrap();
        let child_icon_out = Resolve::run_with_written(
            ResolveInput::new(
                empty_child_set,
                &Facts::in_tree(Arc::clone(&tree), icon_id),
                &Inherited::from_parent(&icon_media_out),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_ancestor_components(&icon_desc),
        )
        .expect("child icon")
        .style;
        assert!((size_px(child_icon_out.layout.width) - 16.0).abs() < 0.05);

        let mut hc_env = env.clone();
        hc_env.forced_colors = ForcedColorsPref::Active;
        let hc_media = Resolve::run_with_written(ResolveInput::new(
            icon_set,
            &Facts::in_tree(Arc::clone(&tree), media_id),
            &Inherited::root(&hc_env),
            &hc_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc icon media")
        .style;
        assert!((hc_media.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05);

        let desc_set =
            Compose::run(ComposeInput::new().with_recipe(empty_description_recipe())).unwrap();
        let desc_desc = desc_set.descendant_component_sheets();
        let link_out = Resolve::run_with_written(
            ResolveInput::new(
                empty_child_set,
                &Facts::in_tree(Arc::clone(&tree), link_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_ancestor_components(&desc_desc),
        )
        .expect("desc link")
        .style;
        assert!(
            link_out
                .text
                .text_decoration_line
                .contains(TextDecorationLineFlags::UNDERLINE)
        );
        assert_eq!(
            link_out.text.color.0,
            theme.color(ColorToken::Primary).expect("primary")
        );
    }
}
