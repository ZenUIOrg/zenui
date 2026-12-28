//! shadcn `--base ui-sdk`（nova 风格）的 `Item` 10 部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/item.tsx` 与 `style-nova.css`：
//! - 导出部件：`ItemGroup`（`role="list"`）、`ItemSeparator`、`Item`（3 变体 × 3 尺寸，多态 `render`）、
//!   `ItemMedia`（3 变体）、`ItemContent`、`ItemTitle`、`ItemDescription`、`ItemActions`、
//!   `ItemHeader`、`ItemFooter`；
//! - 导出配方函数：`item_variants`、`item_variants_part`、`item_media_variants` 及各子部件配方；
//! - `ItemGroup` 通过直接子代 `has-[>[data-slot=item][data-size=sm]]:gap-2.5` 与
//!   `has-[>[data-slot=item][data-size=xs]]:gap-2` 自动收紧子项间距（不被内部小号按钮串扰）；
//! - `ItemMedia` 借助 `group-has-data-[slot=item-description]/item:self-start` 在存在描述时自动顶对齐，
//!   并在 `ItemMediaVariant::Image` 下随 `ItemSize` 缩放为 40px / 32px / 24px；
//! - `ItemContent` 声明 `min-w-0` 允许窄容器内文本收缩，`ItemTitle` / `ItemDescription` 搭配
//!   `line-clamp-*` + `text-ellipsis` 输出省略号，并在 LTR 与 RTL 下自动镜像。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::Role;
use zenui_ui::{Separator as UiSeparator, SeparatorOrientation};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr, semantic_role};

use crate::separator::separator_recipe;

/// shadcn `Item` 的 3 种视觉变体（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ItemVariant {
    /// 透明默认变体（透明 1px 边框，高对比度自动转为可见系统边框）。
    #[default]
    Default,
    /// 描边变体（`border-border`）。
    Outline,
    /// 柔和底色变体（`bg-muted/50`）。
    Muted,
}

impl ItemVariant {
    /// 全部 3 种变体（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 3] = [Self::Default, Self::Outline, Self::Muted];

    /// 写入 `data-variant` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Outline => "outline",
            Self::Muted => "muted",
        }
    }
}

/// shadcn `Item` 的 3 种尺寸档位（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ItemSize {
    /// 默认尺寸（`gap-2.5 px-3 py-2.5`，图片媒体 40px）。
    #[default]
    Default,
    /// 小尺寸（`gap-2.5 px-3 py-2.5`，驱动 `ItemGroup` `gap-2.5` 与图片媒体 32px）。
    Sm,
    /// 超紧凑尺寸（`gap-2 px-2.5 py-2`，菜单内去内边距，描述缩为 `text-xs`，图片媒体 24px）。
    Xs,
}

impl ItemSize {
    /// 全部 3 种尺寸（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 3] = [Self::Default, Self::Sm, Self::Xs];

    /// 写入 `data-size` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Sm => "sm",
            Self::Xs => "xs",
        }
    }
}

/// `ItemMedia` 的 3 种媒体槽变体（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ItemMediaVariant {
    /// 透明自由媒体槽（默认）。
    #[default]
    Default,
    /// 图标媒体槽（未显式指定 `size-*` 的图标默认为 16px）。
    Icon,
    /// 图像媒体槽（40px / 32px / 24px 裁切圆角方框 + `object-cover`）。
    Image,
}

impl ItemMediaVariant {
    /// 全部 3 种变体（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 3] = [Self::Default, Self::Icon, Self::Image];

    /// 写入 `data-variant` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Icon => "icon",
            Self::Image => "image",
        }
    }
}

fn item_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/item flex w-full flex-wrap items-center rounded-lg border text-sm transition-colors duration-100 outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 [&[role=link]]:hover:bg-muted [&[role=link]]:transition-colors"
    )
}

fn item_variant_sheet(variant: ItemVariant) -> &'static Sheet {
    match variant {
        ItemVariant::Default => recipe!(
            root = ::zenui_runtime;
            "border-transparent"
        ),
        ItemVariant::Outline => recipe!(
            root = ::zenui_runtime;
            "border-border"
        ),
        ItemVariant::Muted => recipe!(
            root = ::zenui_runtime;
            "bg-muted/50 border-transparent"
        ),
    }
}

fn item_size_sheet(size: ItemSize) -> &'static Sheet {
    match size {
        ItemSize::Default | ItemSize::Sm => recipe!(
            root = ::zenui_runtime;
            "gap-2.5 px-3 py-2.5"
        ),
        ItemSize::Xs => recipe!(
            root = ::zenui_runtime;
            "gap-2 px-2.5 py-2 in-data-[slot=dropdown-menu-content]:p-0 in-data-[slot=menu-content]:p-0"
        ),
    }
}

/// 返回 `Item` 的三张有序编译期 nova 配方表 `[base, variant, size]`（`Origin::Components`）。
#[must_use]
pub fn item_variants(variant: ItemVariant, size: ItemSize) -> [&'static Sheet; 3] {
    [
        item_base_sheet(),
        item_variant_sheet(variant),
        item_size_sheet(size),
    ]
}

/// 返回携带 `data-slot="item"`、`data-variant`、`data-size` 与三张有序配方表的 [`PartContext`]。
#[must_use]
pub fn item_variants_part(variant: ItemVariant, size: ItemSize) -> PartContext {
    let [base, var_sheet, size_sheet] = item_variants(variant, size);
    PartContext::new()
        .attr(attr("data-slot", "item"))
        .attr(attr("data-variant", variant.as_str()))
        .attr(attr("data-size", size.as_str()))
        .sheet(base)
        .sheet(var_sheet)
        .sheet(size_sheet)
}

fn item_media_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex shrink-0 items-center justify-center gap-2 [&_icon]:pointer-events-none group-has-data-[slot=item-description]/item:translate-y-0.5 group-has-data-[slot=item-description]/item:self-start"
    )
}

fn item_media_variant_sheet(variant: ItemMediaVariant) -> &'static Sheet {
    match variant {
        ItemMediaVariant::Default => recipe!(
            root = ::zenui_runtime;
            "bg-transparent"
        ),
        ItemMediaVariant::Icon => recipe!(
            root = ::zenui_runtime;
            "[&_icon:not([class*='size-'])]:size-4"
        ),
        ItemMediaVariant::Image => recipe!(
            root = ::zenui_runtime;
            "size-10 overflow-hidden rounded-sm group-data-[size=sm]/item:size-8 group-data-[size=xs]/item:size-6 [&_image]:size-full [&_image]:rounded-sm [&_image]:object-cover"
        ),
    }
}

/// 返回 `ItemMedia` 的两张有序编译期 nova 配方表 `[base, variant]`（`Origin::Components`）。
#[must_use]
pub fn item_media_variants(variant: ItemMediaVariant) -> [&'static Sheet; 2] {
    [item_media_base_sheet(), item_media_variant_sheet(variant)]
}

/// `ItemGroup` 列表容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn item_group_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/item-group flex w-full flex-col gap-4 has-[>[data-slot=item][data-size=sm]]:gap-2.5 has-[>[data-slot=item][data-size=xs]]:gap-2"
    )
}

/// `ItemSeparator` 的编译期 nova 附加配方表（叠加在 `separator_recipe` 之后）。
#[must_use]
pub fn item_separator_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "my-2"
    )
}

/// `ItemContent` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn item_content_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex min-w-0 flex-1 flex-col gap-1 group-data-[size=xs]/item:gap-0 [&+[data-slot=item-content]]:flex-none"
    )
}

/// `ItemTitle` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn item_title_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "line-clamp-1 text-ellipsis flex w-fit items-center gap-2 text-sm leading-snug font-medium underline-offset-4"
    )
}

/// `ItemDescription` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn item_description_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "text-muted-foreground line-clamp-2 text-ellipsis text-start text-sm leading-normal font-normal group-data-[size=xs]/item:text-xs [&>[role=link]]:underline [&>[role=link]]:underline-offset-4 [&>[role=link]]:hover:text-primary"
    )
}

/// `ItemActions` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn item_actions_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex items-center gap-2"
    )
}

/// `ItemHeader` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn item_header_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex basis-full items-center justify-between gap-2"
    )
}

/// `ItemFooter` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn item_footer_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex basis-full items-center justify-between gap-2"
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

/// shadcn nova 皮肤的 `ItemGroup` 列表容器（发布 `role="list"`）。
#[component(root = ::zenui_runtime)]
pub fn ItemGroup(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(semantic_role(Role::List))
        .attr(attr("data-slot", "item-group"))
        .sheet(item_group_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `ItemSeparator` 列表分隔线（委托无样式 [`zenui_ui::Separator`]）。
#[component(root = ::zenui_runtime)]
pub fn ItemSeparator(
    #[optional] decorative: bool,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let orientation = SeparatorOrientation::Horizontal;
    let skin = PartContext::new()
        .attr(attr("data-slot", "item-separator"))
        .sheet(separator_recipe(orientation))
        .sheet(item_separator_recipe())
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
        <UiSeparator
            orientation={orientation}
            decorative={decorative}
            render={composed_render}
        />
    }
}

/// shadcn nova 皮肤的 `Item` 列表条目容器。
#[component(root = ::zenui_runtime)]
pub fn Item(
    #[optional] variant: ItemVariant,
    #[optional] size: ItemSize,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = item_variants_part(variant, size).class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `ItemMedia` 前导媒体槽。
#[component(root = ::zenui_runtime)]
pub fn ItemMedia(
    #[optional] variant: ItemMediaVariant,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let [base, var_sheet] = item_media_variants(variant);
    let mut part = PartContext::new()
        .attr(attr("data-slot", "item-media"))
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

/// shadcn nova 皮肤的 `ItemContent` 主内容列。
#[component(root = ::zenui_runtime)]
pub fn ItemContent(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "item-content",
        item_content_recipe(),
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `ItemTitle` 标题部件。
#[component(root = ::zenui_runtime)]
pub fn ItemTitle(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot("item-title", item_title_recipe(), class, render, children)
}

/// shadcn nova 皮肤的 `ItemDescription` 描述部件。
#[component(root = ::zenui_runtime)]
pub fn ItemDescription(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "item-description",
        item_description_recipe(),
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `ItemActions` 尾侧动作区。
#[component(root = ::zenui_runtime)]
pub fn ItemActions(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot(
        "item-actions",
        item_actions_recipe(),
        class,
        render,
        children,
    )
}

/// shadcn nova 皮肤的 `ItemHeader` 顶部整行头区。
#[component(root = ::zenui_runtime)]
pub fn ItemHeader(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot("item-header", item_header_recipe(), class, render, children)
}

/// shadcn nova 皮肤的 `ItemFooter` 底部整行脚区。
#[component(root = ::zenui_runtime)]
pub fn ItemFooter(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    render_slot("item-footer", item_footer_recipe(), class, render, children)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zenui_style::cascade::{
        AlignVal, ColorRgba, Compose, ComposeInput, ElementTree, Environment, Facts, Inherited,
        LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet, SizeValue,
        ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{
        ItemMediaVariant, ItemSize, ItemVariant, item_actions_recipe, item_content_recipe,
        item_description_recipe, item_footer_recipe, item_group_recipe, item_header_recipe,
        item_media_variants, item_separator_recipe, item_title_recipe, item_variants,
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

    fn lp_px(value: LengthPercentage) -> f64 {
        match value {
            LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px length, got {other:?}"),
        }
    }

    #[test]
    fn all_item_recipes_compile_and_resolve_variants_sizes_group_gap_and_media() {
        for sheet in [
            item_group_recipe(),
            item_separator_recipe(),
            item_content_recipe(),
            item_title_recipe(),
            item_description_recipe(),
            item_actions_recipe(),
            item_header_recipe(),
            item_footer_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }
        for variant in ItemVariant::ALL {
            for size in ItemSize::ALL {
                for sheet in item_variants(variant, size) {
                    assert!(sheet.is_compiled());
                }
            }
        }
        for media_var in ItemMediaVariant::ALL {
            for sheet in item_media_variants(media_var) {
                assert!(sheet.is_compiled());
            }
        }

        let theme = Theme::light();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());

        // 1. 三种变体表面色与边框色区分 + polymorphic role="link" 悬停 bg-muted。
        let resolve_item =
            |variant: ItemVariant, size: ItemSize, extra: fn(NodeFacts) -> NodeFacts| {
                let [b, v, s] = item_variants(variant, size);
                let set = Compose::run(
                    ComposeInput::new()
                        .with_recipe(b)
                        .with_recipe(v)
                        .with_recipe(s),
                )
                .unwrap();
                let mut f = NodeFacts::new("view")
                    .with_attr("data-slot", "item")
                    .with_attr("data-variant", variant.as_str())
                    .with_attr("data-size", size.as_str());
                f = attach(attach(attach(f, b), v), s);
                f = extra(f);
                Resolve::run_with_written(ResolveInput::new(
                    set,
                    &Facts::standalone(f),
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                ))
                .expect("resolve item")
                .style
            };

        let def_item = resolve_item(ItemVariant::Default, ItemSize::Default, |f| f);
        let out_item = resolve_item(ItemVariant::Outline, ItemSize::Default, |f| f);
        let mut_item = resolve_item(ItemVariant::Muted, ItemSize::Default, |f| f);
        let link_hover = resolve_item(ItemVariant::Default, ItemSize::Default, |f| {
            f.with_attr("role", "link")
                .with_states(PseudoStateFlags::HOVER)
        });
        assert_eq!(def_item.paint.background_color, ColorRgba::TRANSPARENT);
        assert_eq!(
            out_item.paint.border_color.top.0,
            theme.color(ColorToken::Border).expect("border")
        );
        assert!(mut_item.paint.background_color.alpha() > 0);
        assert_eq!(
            link_hover.paint.background_color.0,
            theme.color(ColorToken::Muted).expect("muted")
        );

        // 2. ItemGroup 按子项 data-size 收紧 gap，ItemMedia::Image 按 ItemSize 缩放且在有描述时顶对齐。
        let group_set = Compose::run(ComposeInput::new().with_recipe(item_group_recipe())).unwrap();
        let [mb, mv] = item_media_variants(ItemMediaVariant::Image);
        let media_set = Compose::run(ComposeInput::new().with_recipe(mb).with_recipe(mv)).unwrap();
        let desc_set =
            Compose::run(ComposeInput::new().with_recipe(item_description_recipe())).unwrap();

        for (size, expected_gap, expected_media_px, expected_desc_font) in [
            (ItemSize::Default, 16.0, 40.0, 14.0),
            (ItemSize::Sm, 10.0, 32.0, 14.0),
            (ItemSize::Xs, 8.0, 24.0, 12.0),
        ] {
            let mut tree = ElementTree::new();
            let root = tree.add_node(None, NodeFacts::new("view")).expect("root");
            let group_id = tree
                .add_node(
                    Some(root),
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "item-group"),
                        item_group_recipe(),
                    ),
                )
                .expect("group");
            let [ib, iv, is] = item_variants(ItemVariant::Outline, size);
            let item_id = tree
                .add_node(
                    Some(group_id),
                    attach(
                        attach(
                            attach(
                                NodeFacts::new("view")
                                    .with_attr("data-slot", "item")
                                    .with_attr("data-variant", "outline")
                                    .with_attr("data-size", size.as_str()),
                                ib,
                            ),
                            iv,
                        ),
                        is,
                    ),
                )
                .expect("item");
            let media_id = tree
                .add_node(
                    Some(item_id),
                    attach(
                        attach(
                            NodeFacts::new("view")
                                .with_attr("data-slot", "item-media")
                                .with_attr("data-variant", "image"),
                            mb,
                        ),
                        mv,
                    ),
                )
                .expect("media");
            let desc_id = tree
                .add_node(
                    Some(item_id),
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "item-description"),
                        item_description_recipe(),
                    ),
                )
                .expect("desc");
            let tree = Arc::new(tree);

            let group_out = Resolve::run_with_written(ResolveInput::new(
                group_set,
                &Facts::in_tree(Arc::clone(&tree), group_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("group")
            .style;
            assert!(
                (lp_px(group_out.layout.row_gap.to_length_percentage()) - expected_gap).abs()
                    < 0.05,
                "{size:?} ItemGroup gap mismatch: got {:?}",
                group_out.layout.row_gap
            );

            let media_out = Resolve::run_with_written(ResolveInput::new(
                media_set,
                &Facts::in_tree(Arc::clone(&tree), media_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("media")
            .style;
            assert!((size_px(media_out.layout.width) - expected_media_px).abs() < 0.05);
            assert_eq!(media_out.layout.align_self, AlignVal::FlexStart);

            let desc_out = Resolve::run_with_written(ResolveInput::new(
                desc_set,
                &Facts::in_tree(Arc::clone(&tree), desc_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("desc")
            .style;
            assert!((desc_out.text.font_size.to_f64_px() - expected_desc_font).abs() < 0.05);
        }

        // 相邻 ItemContent 自动 flex-none；菜单内的 ItemSize::Xs 去除内边距 (p-0)。
        let [base, def_var, xs_size] = item_variants(ItemVariant::Default, ItemSize::Xs);
        let xs_set = Compose::run(
            ComposeInput::new()
                .with_recipe(base)
                .with_recipe(def_var)
                .with_recipe(xs_size),
        )
        .unwrap();
        let content_set =
            Compose::run(ComposeInput::new().with_recipe(item_content_recipe())).unwrap();
        let mut mtree = ElementTree::new();
        let mroot = mtree.add_node(None, NodeFacts::new("view")).expect("root");
        let menu = mtree
            .add_node(
                Some(mroot),
                NodeFacts::new("view").with_attr("data-slot", "dropdown-menu-content"),
            )
            .expect("menu");
        let xs_item = mtree
            .add_node(
                Some(menu),
                attach(
                    attach(
                        attach(
                            NodeFacts::new("view")
                                .with_attr("data-slot", "item")
                                .with_attr("data-variant", "default")
                                .with_attr("data-size", "xs"),
                            base,
                        ),
                        def_var,
                    ),
                    xs_size,
                ),
            )
            .expect("xs item");
        let _c1 = mtree
            .add_node(
                Some(xs_item),
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "item-content"),
                    item_content_recipe(),
                ),
            )
            .expect("c1");
        let c2 = mtree
            .add_node(
                Some(xs_item),
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "item-content"),
                    item_content_recipe(),
                ),
            )
            .expect("c2");
        let mtree = Arc::new(mtree);
        let xs_out = Resolve::run_with_written(ResolveInput::new(
            xs_set,
            &Facts::in_tree(Arc::clone(&mtree), xs_item),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("xs in dropdown")
        .style;
        assert!(lp_px(xs_out.layout.padding.top).abs() < 0.05);
        assert!(lp_px(xs_out.layout.padding.left).abs() < 0.05);
        let c2_out = Resolve::run_with_written(ResolveInput::new(
            content_set,
            &Facts::in_tree(Arc::clone(&mtree), c2),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("second item-content")
        .style;
        assert_eq!(c2_out.layout.flex_grow.to_f32(), 0.0);
        assert_eq!(c2_out.layout.flex_shrink.to_f32(), 0.0);
        assert!(
            (size_px(c2_out.layout.min_width)).abs() < 0.05,
            "ItemContent must resolve min-w-0 so long text shrinks inside flex-wrap Item"
        );

        // ItemGroup 仅响应直接子 Item 的 data-size：默认 Item 内部的小按钮 data-size="sm" 不得劫持组间距。
        let mut ntree = ElementTree::new();
        let nroot = ntree.add_node(None, NodeFacts::new("view")).expect("root");
        let ngroup = ntree
            .add_node(
                Some(nroot),
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "item-group"),
                    item_group_recipe(),
                ),
            )
            .expect("group");
        let nitem = ntree
            .add_node(
                Some(ngroup),
                NodeFacts::new("view")
                    .with_attr("data-slot", "item")
                    .with_attr("data-size", "default"),
            )
            .expect("default item");
        let nactions = ntree
            .add_node(
                Some(nitem),
                NodeFacts::new("view").with_attr("data-slot", "item-actions"),
            )
            .expect("actions");
        let _sm_btn = ntree
            .add_node(
                Some(nactions),
                NodeFacts::new("button")
                    .with_attr("data-slot", "button")
                    .with_attr("data-size", "sm"),
            )
            .expect("sm button");
        let ntree = Arc::new(ntree);
        let ngroup_out = Resolve::run_with_written(ResolveInput::new(
            group_set,
            &Facts::in_tree(Arc::clone(&ntree), ngroup),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("group with nested sm button")
        .style;
        assert!(
            (lp_px(ngroup_out.layout.row_gap.to_length_percentage()) - 16.0).abs() < 0.05,
            "nested Button[data-size=sm] inside default Item must not shrink ItemGroup gap from 16px"
        );

        // ItemTitle 与 ItemDescription 均配置 text-ellipsis，配合 line-clamp 输出省略号而非硬裁切。
        let title_set = Compose::run(ComposeInput::new().with_recipe(item_title_recipe())).unwrap();
        let title_out = Resolve::run_with_written(ResolveInput::new(
            title_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-slot", "item-title"),
                item_title_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("title")
        .style;
        assert_eq!(
            title_out.text.text_overflow,
            zenui_style::cascade::TextOverflowVal::Ellipsis
        );
        let desc_standalone = Resolve::run_with_written(ResolveInput::new(
            desc_set,
            &Facts::standalone(attach(
                NodeFacts::new("view").with_attr("data-slot", "item-description"),
                item_description_recipe(),
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("desc")
        .style;
        assert_eq!(
            desc_standalone.text.text_overflow,
            zenui_style::cascade::TextOverflowVal::Ellipsis
        );
    }
}
