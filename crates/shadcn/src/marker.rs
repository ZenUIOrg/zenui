//! shadcn `--base ui-sdk`（nova 风格）的 `Marker` 3 部件家族与配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/marker.tsx` 与 `style-nova.css`：
//! - 导出部件：`Marker`（3 种变体 + 多态 `render`）、`MarkerIcon`（默认 `aria-hidden="true"`）与
//!   `MarkerContent`；
//! - `MarkerVariant::Separator` 经 `before:` 与 `after:` 伪元素在内容两侧自动拉伸 1px 语义分隔线
//!   （逻辑 `before:me-1` / `after:ms-1` 在 LTR 与 RTL 下对称）；
//! - `MarkerVariant::Border` 提供 `border-b border-border pb-2` 底部底线样式。

use zenui_macro::{component, recipe, view};
use zenui_runtime::Read;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::AttrKey;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr, semantic_state};

/// shadcn `Marker` 的 3 种视觉变体（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarkerVariant {
    /// 紧凑无分隔线默认变体。
    #[default]
    Default,
    /// 两侧水平分隔线居中标记变体（`before:`/`after:` 1px `bg-border` 线）。
    Separator,
    /// 底部边框标记变体（`border-b border-border pb-2`）。
    Border,
}

impl MarkerVariant {
    /// 全部 3 种变体（固定顺序，供测试与 gallery 遍历）。
    pub const ALL: [Self; 3] = [Self::Default, Self::Separator, Self::Border];

    /// 写入 `data-variant` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Separator => "separator",
            Self::Border => "border",
        }
    }
}

fn marker_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/marker relative flex w-full items-center gap-2 text-sm text-muted-foreground [&[role=link]]:hover:text-foreground [&[role=link]]:underline-offset-3 [&[role=link]]:underline [&_icon:not([class*='size-'])]:size-4 min-h-4 text-start"
    )
}

fn marker_variant_sheet(variant: MarkerVariant) -> &'static Sheet {
    match variant {
        MarkerVariant::Default => &Sheet::EMPTY,
        MarkerVariant::Separator => recipe!(
            root = ::zenui_runtime;
            "before:h-px before:min-w-0 before:flex-1 before:bg-border forced-colors:before:bg-[ButtonBorder] after:h-px after:min-w-0 after:flex-1 after:bg-border forced-colors:after:bg-[ButtonBorder] before:me-1 after:ms-1"
        ),
        MarkerVariant::Border => recipe!(
            root = ::zenui_runtime;
            "border-b border-border pb-2"
        ),
    }
}

/// 返回 `Marker` 的两张有序编译期 nova 配方表 `[base, variant]`（`Origin::Components`）。
#[must_use]
pub fn marker_variants(variant: MarkerVariant) -> [&'static Sheet; 2] {
    [marker_base_sheet(), marker_variant_sheet(variant)]
}

/// 返回携带 `data-slot="marker"`、`data-variant` 与有序配方表的 [`PartContext`]。
#[must_use]
pub fn marker_variants_part(variant: MarkerVariant) -> PartContext {
    let [base, var_sheet] = marker_variants(variant);
    let mut part = PartContext::new()
        .attr(attr("data-slot", "marker"))
        .attr(attr("data-variant", variant.as_str()))
        .sheet(base);
    if var_sheet.is_compiled() {
        part = part.sheet(var_sheet);
    }
    part
}

/// `MarkerIcon` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn marker_icon_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "shrink-0 size-4 [&_icon:not([class*='size-'])]:size-4"
    )
}

/// `MarkerContent` 的编译期 nova 配方表（`Origin::Components`）。
#[must_use]
pub fn marker_content_recipe() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "min-w-0 wrap-break-word group-data-[variant=separator]/marker:flex-initial group-data-[variant=separator]/marker:text-center [&>[role=link]]:hover:text-foreground [&>[role=link]]:underline [&>[role=link]]:underline-offset-3"
    )
}

/// shadcn nova 皮肤的 `Marker` 根部件。
#[component(root = ::zenui_runtime)]
pub fn Marker(
    #[optional] variant: MarkerVariant,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = marker_variants_part(variant).class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `MarkerIcon` 装饰图标槽（默认 `aria-hidden="true"`）。
#[component(root = ::zenui_runtime)]
pub fn MarkerIcon(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "marker-icon"))
        .attr(semantic_state(AttrKey::AriaHidden, Read::Static(true)))
        .sheet(marker_icon_recipe())
        .class_input(class);
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// shadcn nova 皮肤的 `MarkerContent` 文本内容部件。
#[component(root = ::zenui_runtime)]
pub fn MarkerContent(
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = PartContext::new()
        .attr(attr("data-slot", "marker-content"))
        .sheet(marker_content_recipe())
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
        Compose, ComposeInput, ElementTree, Environment, Facts, Inherited, LengthPercentage,
        NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet, TextAlignVal,
        TextDecorationLineFlags, ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{MarkerVariant, marker_content_recipe, marker_icon_recipe, marker_variants};

    fn attach(mut facts: NodeFacts, sheet: &'static Sheet) -> NodeFacts {
        for &tok in sheet.tokens().unwrap_or(&[]) {
            facts = facts.with_class(tok);
        }
        facts
    }

    #[test]
    fn marker_variants_compile_and_resolve_border_separator_and_content_alignment() {
        for variant in MarkerVariant::ALL {
            let [base, var_sheet] = marker_variants(variant);
            assert!(base.is_compiled());
            assert_eq!(
                var_sheet.is_compiled(),
                variant != MarkerVariant::Default,
                "Default variant uses empty delta sheet; Separator/Border compile rules"
            );
        }
        assert!(marker_icon_recipe().is_compiled());
        assert!(marker_content_recipe().is_compiled());

        let theme = Theme::light();
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());

        // Border 变体解析 1px border-border 与 pb-2 (8px)。
        let [base, border_sheet] = marker_variants(MarkerVariant::Border);
        let border_set = Compose::run(
            ComposeInput::new()
                .with_recipe(base)
                .with_recipe(border_sheet),
        )
        .unwrap();
        let border_out = Resolve::run_with_written(ResolveInput::new(
            border_set,
            &Facts::standalone(attach(
                attach(
                    NodeFacts::new("view")
                        .with_attr("data-slot", "marker")
                        .with_attr("data-variant", "border"),
                    base,
                ),
                border_sheet,
            )),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("border marker")
        .style;
        assert!((border_out.layout.border_width.bottom.to_f64_px() - 1.0).abs() < 0.05);
        assert_eq!(
            border_out.paint.border_color.bottom.0,
            theme.color(ColorToken::Border).expect("border")
        );
        assert!(matches!(
            border_out.layout.padding.bottom,
            LengthPercentage::Px(px) if (px.to_f64_px() - 8.0).abs() < 0.05
        ));

        // Separator 变体下 MarkerContent 自动居中并启用 link 悬停下划线。
        let [base, sep_sheet] = marker_variants(MarkerVariant::Separator);
        let mut tree = ElementTree::new();
        let root = tree.add_node(None, NodeFacts::new("view")).expect("root");
        let marker_id = tree
            .add_node(
                Some(root),
                attach(
                    attach(
                        NodeFacts::new("view")
                            .with_attr("data-slot", "marker")
                            .with_attr("data-variant", "separator"),
                        base,
                    ),
                    sep_sheet,
                ),
            )
            .expect("marker");
        let content_id = tree
            .add_node(
                Some(marker_id),
                attach(
                    NodeFacts::new("view").with_attr("data-slot", "marker-content"),
                    marker_content_recipe(),
                ),
            )
            .expect("content");
        let link_id = tree
            .add_node(
                Some(content_id),
                NodeFacts::new("text")
                    .with_attr("role", "link")
                    .with_states(PseudoStateFlags::HOVER),
            )
            .expect("link");
        let tree = Arc::new(tree);

        let content_set =
            Compose::run(ComposeInput::new().with_recipe(marker_content_recipe())).unwrap();
        let content_out = Resolve::run_with_written(ResolveInput::new(
            content_set,
            &Facts::in_tree(Arc::clone(&tree), content_id),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("content")
        .style;
        assert_eq!(content_out.text.text_align, TextAlignVal::Center);
        assert_eq!(content_out.layout.flex_grow.to_f32(), 0.0);
        assert_eq!(
            content_out.layout.flex_shrink.to_f32(),
            1.0,
            "Separator MarkerContent must allow shrinking (flex-initial) so long captions wrap instead of overflowing"
        );

        let content_desc = content_set.descendant_component_sheets();
        let empty_set = Compose::run(ComposeInput::new()).unwrap();
        let link_out = Resolve::run_with_written(
            ResolveInput::new(
                empty_set,
                &Facts::in_tree(Arc::clone(&tree), link_id),
                &Inherited::from_parent(&content_out),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_ancestor_components(&content_desc),
        )
        .expect("link")
        .style;
        assert!(
            link_out
                .text
                .text_decoration_line
                .contains(TextDecorationLineFlags::UNDERLINE)
        );
        assert_eq!(
            link_out.text.color.0,
            theme.color(ColorToken::Foreground).expect("fg")
        );

        // Separator 变体的 ::before / ::after 弹性 1px 细线在 LTR、RTL 与 forced-colors 下均正确解析。
        let sep_set =
            Compose::run(ComposeInput::new().with_recipe(base).with_recipe(sep_sheet)).unwrap();
        let marker_facts = Facts::in_tree(Arc::clone(&tree), marker_id);
        let marker_out = Resolve::run_with_written(ResolveInput::new(
            sep_set,
            &marker_facts,
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("marker root")
        .style;
        let expected_border = theme.color(ColorToken::Border).expect("border");

        let before_ltr = Resolve::run_with_written(
            ResolveInput::new(
                sep_set,
                &marker_facts
                    .clone()
                    .with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::Before)),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(&marker_out),
        )
        .expect("marker ::before ltr")
        .style;
        let after_ltr = Resolve::run_with_written(
            ResolveInput::new(
                sep_set,
                &marker_facts
                    .clone()
                    .with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::After)),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(&marker_out),
        )
        .expect("marker ::after ltr")
        .style;
        assert_eq!(before_ltr.paint.background_color.0, expected_border);
        assert_eq!(after_ltr.paint.background_color.0, expected_border);
        assert!(matches!(
            before_ltr.layout.margin.right,
            zenui_style::cascade::LengthPercentageOrAuto::Value(LengthPercentage::Px(px))
                if (px.to_f64_px() - 4.0).abs() < 0.05
        ));
        assert!(matches!(
            after_ltr.layout.margin.left,
            zenui_style::cascade::LengthPercentageOrAuto::Value(LengthPercentage::Px(px))
                if (px.to_f64_px() - 4.0).abs() < 0.05
        ));

        let mut hc_env = env.clone();
        hc_env.forced_colors = zenui_style::cascade::ForcedColorsPref::Active;
        let before_hc = Resolve::run_with_written(
            ResolveInput::new(
                sep_set,
                &marker_facts
                    .clone()
                    .with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::Before)),
                &Inherited::root(&hc_env),
                &hc_env,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(&marker_out),
        )
        .expect("marker ::before hc")
        .style;
        let after_hc = Resolve::run_with_written(
            ResolveInput::new(
                sep_set,
                &marker_facts
                    .with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::After)),
                &Inherited::root(&hc_env),
                &hc_env,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(&marker_out),
        )
        .expect("marker ::after hc")
        .style;
        assert_eq!(
            before_hc.paint.background_color,
            hc_env.system_colors.button_border
        );
        assert_eq!(
            after_hc.paint.background_color,
            hc_env.system_colors.button_border
        );

        // RTL 下逻辑 before:me-1 / after:ms-1 镜像为 margin-left: 4px 与 margin-right: 4px。
        let mut rtl_env = env.clone();
        rtl_env.direction = zenui_style::cascade::CascadeDirection::Rtl;
        let mut rtl_marker_node = attach(
            attach(
                NodeFacts::new("view")
                    .with_attr("data-slot", "marker")
                    .with_attr("data-variant", "separator"),
                base,
            ),
            sep_sheet,
        );
        rtl_marker_node.direction = Some(zenui_style::cascade::CascadeDirection::Rtl);
        let rtl_facts = Facts::standalone(rtl_marker_node);
        let rtl_marker_out = Resolve::run_with_written(ResolveInput::new(
            sep_set,
            &rtl_facts,
            &Inherited::root(&rtl_env),
            &rtl_env,
            ThemeGeneration::INITIAL,
        ))
        .expect("marker root rtl")
        .style;
        let before_rtl = Resolve::run_with_written(
            ResolveInput::new(
                sep_set,
                &rtl_facts
                    .clone()
                    .with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::Before)),
                &Inherited::root(&rtl_env),
                &rtl_env,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(&rtl_marker_out),
        )
        .expect("marker ::before rtl")
        .style;
        let after_rtl = Resolve::run_with_written(
            ResolveInput::new(
                sep_set,
                &rtl_facts
                    .with_pseudo_element(Some(zenui_style::cascade::CascadePseudoElement::After)),
                &Inherited::root(&rtl_env),
                &rtl_env,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(&rtl_marker_out),
        )
        .expect("marker ::after rtl")
        .style;
        assert!(matches!(
            before_rtl.layout.margin.left,
            zenui_style::cascade::LengthPercentageOrAuto::Value(LengthPercentage::Px(px))
                if (px.to_f64_px() - 4.0).abs() < 0.05
        ));
        assert!(matches!(
            after_rtl.layout.margin.right,
            zenui_style::cascade::LengthPercentageOrAuto::Value(LengthPercentage::Px(px))
                if (px.to_f64_px() - 4.0).abs() < 0.05
        ));
    }
}
