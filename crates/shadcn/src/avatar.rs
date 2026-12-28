//! shadcn `--base ui-sdk`（nova 风格）的 `Avatar` 6 部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/avatar.tsx` 与 `style-nova.css`：
//! - 导出部件：`Avatar`、`AvatarImage`、`AvatarFallback`、`AvatarBadge`、`AvatarGroup`、
//!   `AvatarGroupCount` 以及尺寸枚举 [`AvatarSize`]；
//! - `Avatar`、`AvatarImage` 与 `AvatarFallback` 委托给无样式 [`zenui_ui::Avatar`] /
//!   [`zenui_ui::AvatarImage`] / [`zenui_ui::AvatarFallback`]，共享显式 [`zenui_ui::AvatarContext`] /
//!   [`zenui_ui::AvatarStatus`] 同步 `data-loading-status` 与可见性切换；
//! - `Avatar` 通过 `after:` 伪元素描边 + `mix-blend-darken`/`dark:after:mix-blend-lighten`
//!   提供柔和内环，高对比度下自动补 1px 系统边框并隐藏 `::after` 避免双边框；`AvatarBadge` 使用逻辑 `end-0` 在 RTL 下自动镜像；
//! - `AvatarGroupCount` 经直接子代 `group-has-[>[data-slot=avatar][data-size=lg]]/avatar-group:*` 与 `sm` 条件自适应同组尺寸。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_ui::{
    Avatar as UiAvatar, AvatarFallback as UiAvatarFallback, AvatarImage as UiAvatarImage,
    AvatarStatus,
};
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// shadcn `Avatar` 的 3 种尺寸档位（镜像 `data-size="sm" | "default" | "lg"`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AvatarSize {
    /// 紧凑尺寸（24×24）。
    Sm,
    /// 默认尺寸（32×32）。
    #[default]
    Default,
    /// 大尺寸（40×40）。
    Lg,
}

impl AvatarSize {
    /// 全部 3 种尺寸档位（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 3] = [Self::Sm, Self::Default, Self::Lg];

    /// 写入 `data-size` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Default => "default",
            Self::Lg => "lg",
        }
    }
}

/// `Avatar` 根容器的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn avatar_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/avatar relative flex shrink-0 select-none size-8 rounded-full after:rounded-full data-[size=lg]:size-10 data-[size=sm]:size-6 after:absolute after:inset-0 after:border after:border-border after:mix-blend-darken dark:after:mix-blend-lighten forced-colors:after:hidden forced-colors:border forced-colors:border-border"
    )
}

/// `AvatarImage` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn avatar_image_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "aspect-square size-full object-cover rounded-full"
    )
}

/// `AvatarFallback` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn avatar_fallback_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "flex size-full items-center justify-center bg-muted text-muted-foreground rounded-full text-sm group-data-[size=sm]/avatar:text-xs"
    )
}

/// `AvatarBadge` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn avatar_badge_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "absolute end-0 bottom-0 z-10 flex items-center justify-center rounded-full bg-primary text-primary-foreground ring-2 ring-background select-none forced-colors:border forced-colors:border-border group-data-[size=sm]/avatar:size-2 group-data-[size=sm]/avatar:[&>icon]:hidden group-data-[size=default]/avatar:size-2.5 group-data-[size=default]/avatar:[&>icon]:size-2 group-data-[size=lg]/avatar:size-3 group-data-[size=lg]/avatar:[&>icon]:size-2"
    )
}

/// `AvatarGroup` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn avatar_group_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/avatar-group flex -space-x-2 *:data-[slot=avatar]:ring-2 *:data-[slot=avatar]:ring-background"
    )
}

/// `AvatarGroupCount` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn avatar_group_count_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "relative flex shrink-0 items-center justify-center ring-2 ring-background bg-muted text-muted-foreground size-8 rounded-full text-sm forced-colors:border forced-colors:border-border group-has-[>[data-slot=avatar][data-size=lg]]/avatar-group:size-10 group-has-[>[data-slot=avatar][data-size=sm]]/avatar-group:size-6 [&>icon]:size-4 group-has-[>[data-slot=avatar][data-size=lg]]/avatar-group:[&>icon]:size-5 group-has-[>[data-slot=avatar][data-size=sm]]/avatar-group:[&>icon]:size-3"
    )
}

/// shadcn nova 皮肤的 `Avatar` 根部件。
#[component(root = ::zenui_runtime)]
pub fn Avatar(
    #[optional] size: AvatarSize,
    #[optional] status: Option<AvatarStatus>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "avatar"))
        .attr(attr("data-size", size.as_str()))
        .sheet(avatar_recipe())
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
        <UiAvatar
            status={status}
            render={composed_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `AvatarImage` 部件。
#[component(root = ::zenui_runtime)]
pub fn AvatarImage(
    src: impl Into<String>,
    #[optional] alt: Option<String>,
    #[optional] status: Option<AvatarStatus>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
) -> MountResult<MountPlan> {
    let src: String = src.into();
    let skin = PartContext::new()
        .attr(attr("data-slot", "avatar-image"))
        .sheet(avatar_image_recipe())
        .class_input(class);
    let composed_render = match render {
        Some(user_render) => PartRenderer::from(move |base_part: PartContext| {
            user_render.render(skin.merge(base_part))
        }),
        None => PartRenderer::from(move |base_part: PartContext| {
            let merged = skin.merge(base_part);
            view! { root = ::zenui_runtime; <image part={merged} /> }
        }),
    };
    view! {
        root = ::zenui_runtime;
        <UiAvatarImage
            src={src}
            alt={alt}
            status={status}
            render={composed_render}
        />
    }
}

/// shadcn nova 皮肤的 `AvatarFallback` 部件。
#[component(root = ::zenui_runtime)]
pub fn AvatarFallback(
    #[optional] status: Option<AvatarStatus>,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let skin = PartContext::new()
        .attr(attr("data-slot", "avatar-fallback"))
        .sheet(avatar_fallback_recipe())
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
        <UiAvatarFallback
            status={status}
            render={composed_render}
            children={children}
        />
    }
}

/// shadcn nova 皮肤的 `AvatarBadge` 角标部件（落在头像逻辑尾侧底部）。
#[component(root = ::zenui_runtime)]
pub fn AvatarBadge(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "avatar-badge"))
        .sheet(avatar_badge_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `AvatarGroup` 重叠头像组容器。
#[component(root = ::zenui_runtime)]
pub fn AvatarGroup(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "avatar-group"))
        .sheet(avatar_group_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `AvatarGroupCount` 溢出计数圆徽。
#[component(root = ::zenui_runtime)]
pub fn AvatarGroupCount(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "avatar-group-count"))
        .sheet(avatar_group_count_recipe())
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
        ForcedColorsPref, Inherited, LengthPercentage, LengthPercentageOrAuto, NodeFacts, Resolve,
        ResolveInput, Sheet, SizeValue, ThemeGeneration,
    };
    use zenui_style::theme::Theme;

    use super::{
        AvatarSize, avatar_badge_recipe, avatar_fallback_recipe, avatar_group_count_recipe,
        avatar_group_recipe, avatar_image_recipe, avatar_recipe,
    };

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn size_px(value: SizeValue) -> f64 {
        match value {
            SizeValue::Length(LengthPercentage::Px(px)) => px.to_f64_px(),
            other => panic!("expected px size, got {other:?}"),
        }
    }

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn all_avatar_recipes_compile_and_scale_sizes_badge_and_group_count() {
        for sheet in [
            avatar_recipe(),
            avatar_image_recipe(),
            avatar_fallback_recipe(),
            avatar_badge_recipe(),
            avatar_group_recipe(),
            avatar_group_count_recipe(),
        ] {
            assert!(sheet.is_compiled());
        }

        let env = themed_env(Theme::light());
        let group_set =
            Compose::run(ComposeInput::new().with_recipe(avatar_group_recipe())).unwrap();
        let avatar_set = Compose::run(ComposeInput::new().with_recipe(avatar_recipe())).unwrap();
        let fallback_set =
            Compose::run(ComposeInput::new().with_recipe(avatar_fallback_recipe())).unwrap();
        let badge_set =
            Compose::run(ComposeInput::new().with_recipe(avatar_badge_recipe())).unwrap();
        let count_set =
            Compose::run(ComposeInput::new().with_recipe(avatar_group_count_recipe())).unwrap();

        for (size, expected_px, expected_badge_px, expected_fallback_font) in [
            (AvatarSize::Sm, 24.0, 8.0, 12.0),
            (AvatarSize::Default, 32.0, 10.0, 14.0),
            (AvatarSize::Lg, 40.0, 12.0, 14.0),
        ] {
            let mut tree = ElementTree::new();
            let root = tree.add_node(None, NodeFacts::new("view")).expect("root");
            let group_id = tree
                .add_node(
                    Some(root),
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "avatar-group"),
                        avatar_group_recipe(),
                    ),
                )
                .expect("group");
            let avatar_id = tree
                .add_node(
                    Some(group_id),
                    attach(
                        NodeFacts::new("view")
                            .with_attr("data-slot", "avatar")
                            .with_attr("data-size", size.as_str()),
                        avatar_recipe(),
                    ),
                )
                .expect("avatar");
            let fallback_id = tree
                .add_node(
                    Some(avatar_id),
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "avatar-fallback"),
                        avatar_fallback_recipe(),
                    ),
                )
                .expect("fallback");
            let badge_id = tree
                .add_node(
                    Some(avatar_id),
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "avatar-badge"),
                        avatar_badge_recipe(),
                    ),
                )
                .expect("badge");
            let badge_icon_id = tree
                .add_node(Some(badge_id), NodeFacts::new("icon"))
                .expect("badge icon");
            let count_id = tree
                .add_node(
                    Some(group_id),
                    attach(
                        NodeFacts::new("view").with_attr("data-slot", "avatar-group-count"),
                        avatar_group_count_recipe(),
                    ),
                )
                .expect("count");
            let tree = Arc::new(tree);

            let group_desc = group_set.descendant_component_sheets();
            let avatar_out = Resolve::run_with_written(
                ResolveInput::new(
                    avatar_set,
                    &Facts::in_tree(Arc::clone(&tree), avatar_id),
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                )
                .with_ancestor_components(&group_desc),
            )
            .expect("resolve avatar")
            .style;
            assert!((size_px(avatar_out.layout.width) - expected_px).abs() < 0.05);
            assert!((size_px(avatar_out.layout.height) - expected_px).abs() < 0.05);
            assert!(
                !avatar_out
                    .paint
                    .box_shadow
                    .as_deref()
                    .unwrap_or(&[])
                    .is_empty(),
                "AvatarGroup *:data-[slot=avatar]:ring-2 must propagate to child Avatar"
            );

            let avatar_inherited = Inherited::from_parent(&avatar_out);
            let fallback_out = Resolve::run_with_written(ResolveInput::new(
                fallback_set,
                &Facts::in_tree(Arc::clone(&tree), fallback_id),
                &avatar_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve fallback")
            .style;
            assert!(
                (fallback_out.text.font_size.to_f64_px() - expected_fallback_font).abs() < 0.05
            );

            let badge_out = Resolve::run_with_written(ResolveInput::new(
                badge_set,
                &Facts::in_tree(Arc::clone(&tree), badge_id),
                &avatar_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve badge")
            .style;
            assert!((size_px(badge_out.layout.width) - expected_badge_px).abs() < 0.05);
            assert_eq!(
                badge_out.paint.background_blend_mode,
                zenui_style::cascade::BlendModeVal::Normal,
                "AvatarBadge has no background-image and must keep Normal blend mode to stay on Pure SDF"
            );

            let badge_desc = badge_set.descendant_component_sheets();
            let empty_set = Compose::run(ComposeInput::new()).unwrap();
            let badge_icon_out = Resolve::run_with_written(
                ResolveInput::new(
                    empty_set,
                    &Facts::in_tree(Arc::clone(&tree), badge_icon_id),
                    &Inherited::from_parent(&badge_out),
                    &env,
                    ThemeGeneration::INITIAL,
                )
                .with_ancestor_components(&badge_desc),
            )
            .expect("resolve badge icon")
            .style;
            if size == AvatarSize::Sm {
                assert_eq!(badge_icon_out.layout.display, DisplayVal::None);
            } else {
                assert!((size_px(badge_icon_out.layout.width) - 8.0).abs() < 0.05);
            }

            let count_out = Resolve::run_with_written(ResolveInput::new(
                count_set,
                &Facts::in_tree(Arc::clone(&tree), count_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve count")
            .style;
            assert!(
                (size_px(count_out.layout.width) - expected_px).abs() < 0.05,
                "AvatarGroupCount must match sibling {size:?} Avatar size ({expected_px}px)"
            );
        }

        // RTL 下 AvatarBadge 的逻辑 `end-0` 镜像到物理 left=0，且高对比度下补 1px 系统边框。
        let mut rtl_hc = themed_env(Theme::light());
        rtl_hc.direction = CascadeDirection::Rtl;
        rtl_hc.forced_colors = ForcedColorsPref::Active;
        let mut badge_facts = attach(
            NodeFacts::new("view").with_attr("data-slot", "avatar-badge"),
            avatar_badge_recipe(),
        );
        badge_facts.direction = Some(CascadeDirection::Rtl);
        let rtl_badge = Resolve::run_with_written(ResolveInput::new(
            badge_set,
            &Facts::standalone(badge_facts),
            &Inherited::root(&rtl_hc),
            &rtl_hc,
            ThemeGeneration::INITIAL,
        ))
        .expect("rtl hc badge")
        .style;
        assert!(
            matches!(rtl_badge.layout.insets.left, LengthPercentageOrAuto::Value(LengthPercentage::Px(px)) if px.to_f64_px().abs() < 0.05),
            "RTL AvatarBadge end-0 must resolve to left: 0px"
        );
        assert!((rtl_badge.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05);

        // forced-colors 下 Avatar 根保持 1px 系统边框且隐藏 ::after，避免 2px 双边框。
        let av_facts = attach(
            NodeFacts::new("view")
                .with_attr("data-slot", "avatar")
                .with_attr("data-size", "default"),
            avatar_recipe(),
        );
        let hc_avatar = Resolve::run_with_written(ResolveInput::new(
            avatar_set,
            &Facts::standalone(av_facts.clone()),
            &Inherited::root(&rtl_hc),
            &rtl_hc,
            ThemeGeneration::INITIAL,
        ))
        .expect("hc avatar")
        .style;
        assert!((hc_avatar.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05);
        let hc_after = Resolve::run_with_written(
            ResolveInput::new(
                avatar_set,
                &Facts::standalone(av_facts)
                    .with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::After)),
                &Inherited::root(&rtl_hc),
                &rtl_hc,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(&hc_avatar),
        )
        .expect("hc avatar ::after")
        .style;
        assert_eq!(
            hc_after.layout.display,
            zenui_style::cascade::DisplayVal::None
        );

        // 负向用例：AvatarGroup 内部深层嵌套或非 Avatar 子节点携带 data-size="lg" 不应放大 AvatarGroupCount。
        let mut neg_tree = ElementTree::new();
        let neg_root = neg_tree
            .add_node(None, NodeFacts::new("view"))
            .expect("neg root");
        let neg_group = neg_tree
            .add_node(
                Some(neg_root),
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "avatar-group"),
                    avatar_group_recipe(),
                ),
            )
            .expect("neg group");
        let neg_avatar = neg_tree
            .add_node(
                Some(neg_group),
                attach(
                    NodeFacts::new("view")
                        .with_attr("data-slot", "avatar")
                        .with_attr("data-size", "default"),
                    avatar_recipe(),
                ),
            )
            .expect("neg avatar");
        let _nested_lg = neg_tree
            .add_node(
                Some(neg_avatar),
                NodeFacts::new("view")
                    .with_attr("data-slot", "avatar")
                    .with_attr("data-size", "lg"),
            )
            .expect("nested lg");
        let _direct_non_avatar_lg = neg_tree
            .add_node(
                Some(neg_group),
                NodeFacts::new("view")
                    .with_attr("data-slot", "badge")
                    .with_attr("data-size", "lg"),
            )
            .expect("direct non-avatar lg");
        let neg_count = neg_tree
            .add_node(
                Some(neg_group),
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "avatar-group-count"),
                    avatar_group_count_recipe(),
                ),
            )
            .expect("neg count");
        let neg_tree = Arc::new(neg_tree);
        let neg_count_out = Resolve::run_with_written(ResolveInput::new(
            count_set,
            &Facts::in_tree(Arc::clone(&neg_tree), neg_count),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("neg count")
        .style;
        assert!(
            (size_px(neg_count_out.layout.width) - 32.0).abs() < 0.05,
            "nested non-direct-child data-size=lg must not resize AvatarGroupCount away from 32px, got {:?}",
            neg_count_out.layout.width
        );
    }
}
