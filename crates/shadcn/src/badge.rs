//! shadcn `--base ui-sdk`（nova 风格）的 `Badge` 皮肤部件与两层有序配方表。
//!
//! 对齐 shadcn `bases/ui-sdk/ui/badge.tsx` 与 `style-nova.css`（`.cn-badge` 与 6 种变体）：
//! - **两张有序编译期配方表（`Origin::Components`）**：`[base, variant]` 依次叠加，
//!   调用方 `class`（`Origin::Utilities`）天然覆写配方；
//! - **多态 `render`**：通过 [`PartRenderer`] 可将徽标渲染为链接（`<text role="link" part={part} />`）
//!   或按钮，并在自身带 `role="link"` 时激活 `[&[role=link]]:hover:*` 交互态；
//! - **逻辑光学图标留白**：使用直接子代 `has-[>[data-icon=inline-start]]:ps-1.5` 与
//!   `has-[>[data-icon=inline-end]]:pe-1.5`，在 LTR 与 RTL 下均对称贴合，直接子图标固定为 `size-3!`（12px）。

use zenui_macro::{component, recipe, view};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::cascade::Sheet;
use zenui_view::{Children, ClassInput, PartContext, PartRenderer, attr};

/// shadcn `Badge` 的 6 种视觉变体（镜像 `style-nova.css`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BadgeVariant {
    /// 主徽标：强调色底与反色文字（默认）。
    #[default]
    Default,
    /// 次级徽标：柔和次级底色与次级前景文字。
    Secondary,
    /// 破坏性徽标：低不透明度危险色调底与危险色文字/焦点环。
    Destructive,
    /// 描边徽标：边框与默认前景色。
    Outline,
    /// 幽灵徽标：静默无底，悬停时显示柔和底色。
    Ghost,
    /// 链接外观徽标：强调色文字，悬停下划线并偏移 4px。
    Link,
}

impl BadgeVariant {
    /// 全部 6 种变体（固定顺序，供测试与 gallery 矩阵遍历）。
    pub const ALL: [Self; 6] = [
        Self::Default,
        Self::Secondary,
        Self::Destructive,
        Self::Outline,
        Self::Ghost,
        Self::Link,
    ];

    /// 写入 `data-variant` 属性的规范值。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Secondary => "secondary",
            Self::Destructive => "destructive",
            Self::Outline => "outline",
            Self::Ghost => "ghost",
            Self::Link => "link",
        }
    }
}

fn badge_base_sheet() -> &'static Sheet {
    recipe!(
        root = ::zenui_runtime;
        "group/badge flex w-fit shrink-0 items-center justify-center overflow-hidden whitespace-nowrap h-5 gap-1 rounded-4xl border border-transparent px-2 py-0.5 text-xs font-medium transition-all has-[>[data-icon=inline-end]]:pe-1.5 has-[>[data-icon=inline-start]]:ps-1.5 focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-invalid:border-destructive aria-invalid:ring-[3px] aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 [&>icon]:pointer-events-none [&>icon]:size-3!"
    )
}

fn badge_variant_sheet(variant: BadgeVariant) -> &'static Sheet {
    match variant {
        BadgeVariant::Default => recipe!(
            root = ::zenui_runtime;
            "bg-primary text-primary-foreground [&[role=link]]:hover:bg-primary/80"
        ),
        BadgeVariant::Secondary => recipe!(
            root = ::zenui_runtime;
            "bg-secondary text-secondary-foreground [&[role=link]]:hover:bg-secondary/80"
        ),
        BadgeVariant::Destructive => recipe!(
            root = ::zenui_runtime;
            "bg-destructive/10 [&[role=link]]:hover:bg-destructive/20 focus-visible:ring-destructive/20 dark:focus-visible:ring-destructive/40 text-destructive dark:bg-destructive/20"
        ),
        BadgeVariant::Outline => recipe!(
            root = ::zenui_runtime;
            "border-border text-foreground [&[role=link]]:hover:bg-muted [&[role=link]]:hover:text-muted-foreground"
        ),
        BadgeVariant::Ghost => recipe!(
            root = ::zenui_runtime;
            "hover:bg-muted hover:text-muted-foreground dark:hover:bg-muted/50"
        ),
        BadgeVariant::Link => recipe!(
            root = ::zenui_runtime;
            "text-primary underline-offset-4 hover:underline"
        ),
    }
}

/// 返回 `Badge` 的两张有序编译期 nova 配方表 `[base, variant]`（`Origin::Components`）。
#[must_use]
pub fn badge_variants(variant: BadgeVariant) -> [&'static Sheet; 2] {
    [badge_base_sheet(), badge_variant_sheet(variant)]
}

/// 返回携带 `data-slot="badge"`、`data-variant` 与两张有序配方表的 [`PartContext`]。
#[must_use]
pub fn badge_variants_part(variant: BadgeVariant) -> PartContext {
    let [base, var_sheet] = badge_variants(variant);
    PartContext::new()
        .attr(attr("data-slot", "badge"))
        .attr(attr("data-variant", variant.as_str()))
        .sheet(base)
        .sheet(var_sheet)
}

/// shadcn nova 皮肤的 `Badge` 组件。
///
/// 支持 6 种变体、调用方 `class` 覆写、多态 `render`（如渲染为 `<text role="link" part={part} />`）
/// 以及 `view!` 一等属性透传（`aria:*`、`data:*`、`on:*`、`style`/`style:*`、`ref` 等）。
#[component(root = ::zenui_runtime)]
pub fn Badge(
    #[optional] variant: BadgeVariant,
    #[optional] class: ClassInput,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let mut part = badge_variants_part(variant).class_input(class);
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
        CascadeDirection, ColorRgba, Compose, ComposeInput, ElementTree, Environment, Facts,
        ForcedColorsPref, Inherited, LengthPercentage, NodeFacts, PointerEventsVal,
        PseudoStateFlags, Resolve, ResolveInput, SizeValue, TextDecorationLineFlags,
        ThemeGeneration,
    };
    use zenui_style::theme::Theme;
    use zenui_style::token::ColorToken;

    use super::{BadgeVariant, badge_variants};

    fn themed_env(theme: Theme) -> Environment {
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        env
    }

    fn resolve_badge(
        variant: BadgeVariant,
        facts_fn: impl FnOnce(NodeFacts) -> NodeFacts,
        env: &Environment,
    ) -> zenui_style::cascade::ComputedStyle {
        let sheets = badge_variants(variant);
        let mut compose = ComposeInput::new();
        let mut facts = NodeFacts::new("view")
            .with_attr("data-slot", "badge")
            .with_attr("data-variant", variant.as_str());
        for sheet in sheets {
            compose = compose.with_recipe(sheet);
            for &tok in sheet.tokens().unwrap_or(&[]) {
                facts = facts.with_class(tok);
            }
        }
        facts = facts_fn(facts);
        let set = Compose::run(compose).expect("compose badge sheets");
        let facts = Facts::standalone(facts);
        Resolve::run_with_written(ResolveInput::new(
            set,
            &facts,
            &Inherited::root(env),
            env,
            ThemeGeneration::INITIAL,
        ))
        .expect("resolve badge")
        .style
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
    fn all_six_badge_variants_compile_and_resolve_distinct_surfaces() {
        let env = themed_env(Theme::light());
        for variant in BadgeVariant::ALL {
            for sheet in badge_variants(variant) {
                assert!(sheet.is_compiled());
            }
            let style = resolve_badge(variant, |f| f, &env);
            assert!(
                (size_px(style.layout.height) - 20.0).abs() < 0.05,
                "{variant:?} must resolve h-5 (20px)"
            );
            assert!(
                (style.text.font_size.to_f64_px() - 12.0).abs() < 0.05,
                "{variant:?} must resolve text-xs (12px)"
            );
        }

        let theme = Theme::light();
        let token = |tok: ColorToken| theme.color(tok).expect("theme token");

        let default_idle = resolve_badge(BadgeVariant::Default, |f| f, &env);
        assert_eq!(
            default_idle.paint.background_color.0,
            token(ColorToken::Primary)
        );
        assert_eq!(
            default_idle.text.color.0,
            token(ColorToken::PrimaryForeground)
        );

        let secondary_idle = resolve_badge(BadgeVariant::Secondary, |f| f, &env);
        assert_eq!(
            secondary_idle.paint.background_color.0,
            token(ColorToken::Secondary)
        );
        assert_eq!(
            secondary_idle.text.color.0,
            token(ColorToken::SecondaryForeground)
        );
        assert_ne!(
            secondary_idle.paint.background_color,
            default_idle.paint.background_color
        );

        let destructive_idle = resolve_badge(BadgeVariant::Destructive, |f| f, &env);
        assert_eq!(
            destructive_idle.text.color.0,
            token(ColorToken::Destructive)
        );
        assert!(destructive_idle.paint.background_color.alpha() > 0);
        assert_ne!(
            destructive_idle.paint.background_color,
            default_idle.paint.background_color
        );
        assert_ne!(
            destructive_idle.paint.background_color,
            secondary_idle.paint.background_color
        );

        let outline_idle = resolve_badge(BadgeVariant::Outline, |f| f, &env);
        assert_eq!(outline_idle.paint.background_color, ColorRgba::TRANSPARENT);
        assert_eq!(outline_idle.text.color.0, token(ColorToken::Foreground));
        assert_eq!(
            outline_idle.paint.border_color.top.0,
            token(ColorToken::Border)
        );

        let ghost_idle = resolve_badge(BadgeVariant::Ghost, |f| f, &env);
        assert_eq!(ghost_idle.paint.background_color, ColorRgba::TRANSPARENT);
        let ghost_hover = resolve_badge(
            BadgeVariant::Ghost,
            |f| f.with_states(PseudoStateFlags::HOVER),
            &env,
        );
        assert_eq!(
            ghost_hover.paint.background_color.0,
            token(ColorToken::Muted)
        );
        assert_eq!(ghost_hover.text.color.0, token(ColorToken::MutedForeground));

        let link_idle = resolve_badge(BadgeVariant::Link, |f| f, &env);
        assert_eq!(link_idle.paint.background_color, ColorRgba::TRANSPARENT);
        assert_eq!(link_idle.text.color.0, token(ColorToken::Primary));

        let default_hover_plain = resolve_badge(
            BadgeVariant::Default,
            |f| f.with_states(PseudoStateFlags::HOVER),
            &env,
        );
        let default_hover_link = resolve_badge(
            BadgeVariant::Default,
            |f| {
                f.with_attr("role", "link")
                    .with_states(PseudoStateFlags::HOVER)
            },
            &env,
        );
        assert_eq!(
            default_idle.paint.background_color, default_hover_plain.paint.background_color,
            "non-link default badge must not darken on hover"
        );
        assert_ne!(
            default_idle.paint.background_color, default_hover_link.paint.background_color,
            "polymorphic role=link default badge must activate [&[role=link]]:hover:bg-primary/80"
        );

        let link_hover = resolve_badge(
            BadgeVariant::Link,
            |f| f.with_states(PseudoStateFlags::HOVER),
            &env,
        );
        assert!(
            link_hover
                .text
                .text_decoration_line
                .contains(TextDecorationLineFlags::UNDERLINE)
        );

        let mut hc_env = env.clone();
        hc_env.forced_colors = ForcedColorsPref::Active;
        for variant in BadgeVariant::ALL {
            let hc_style = resolve_badge(variant, |f| f, &hc_env);
            assert!(
                (hc_style.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05
                    && hc_style.paint.border_color.top.alpha() == 255,
                "forced-colors {variant:?} badge must keep an opaque 1px system border via border border-transparent"
            );
        }

        let invalid_badge = resolve_badge(
            BadgeVariant::Default,
            |f| f.with_attr("aria-invalid", "true"),
            &env,
        );
        assert!(
            !invalid_badge
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "aria-invalid Badge must emit a 3px destructive ring via aria-invalid:ring-[3px]"
        );
    }

    #[test]
    fn badge_direct_icon_and_logical_inline_icon_padding_work_in_ltr_and_rtl() {
        let sheets = badge_variants(BadgeVariant::Default);
        let mut compose = ComposeInput::new();
        for sheet in sheets {
            compose = compose.with_recipe(sheet);
        }
        let badge_set = Compose::run(compose).unwrap();

        for (dir, expected_left, expected_right) in [
            (CascadeDirection::Ltr, 6.0, 8.0),
            (CascadeDirection::Rtl, 8.0, 6.0),
        ] {
            let mut env = themed_env(Theme::light());
            env.direction = dir;
            let mut tree = ElementTree::new();
            let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
            let mut badge_facts = NodeFacts::new("view")
                .with_attr("data-slot", "badge")
                .with_attr("data-variant", "default");
            badge_facts.direction = Some(dir);
            for sheet in sheets {
                for &tok in sheet.tokens().unwrap_or(&[]) {
                    badge_facts = badge_facts.with_class(tok);
                }
            }
            let badge_id = tree.add_node(Some(root_id), badge_facts).expect("badge");
            let icon_id = tree
                .add_node(
                    Some(badge_id),
                    NodeFacts::new("icon").with_attr("data-icon", "inline-start"),
                )
                .expect("icon");
            let tree = Arc::new(tree);

            let resolved = Resolve::run_with_written(ResolveInput::new(
                badge_set,
                &Facts::in_tree(Arc::clone(&tree), badge_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve badge")
            .style;
            assert!(
                (lp_px(resolved.layout.padding.left) - expected_left).abs() < 0.05
                    && (lp_px(resolved.layout.padding.right) - expected_right).abs() < 0.05,
                "{dir:?} inline-start icon padding mismatch: got {:?}",
                resolved.layout.padding
            );

            // 直接子 `<icon>` 在 LTR 与 RTL 下均经 `[&>icon]:size-3!` 与 `[&>icon]:pointer-events-none` 生效。
            let icon_set = Compose::run(ComposeInput::new().with_recipe(sheets[0])).unwrap();
            let icon_style = Resolve::run_with_written(ResolveInput::new(
                icon_set,
                &Facts::in_tree(Arc::clone(&tree), icon_id),
                &Inherited::from_parent(&resolved),
                &env,
                ThemeGeneration::INITIAL,
            ))
            .expect("resolve icon")
            .style;
            assert!((size_px(icon_style.layout.width) - 12.0).abs() < 0.05);
            assert!((size_px(icon_style.layout.height) - 12.0).abs() < 0.05);
            assert_eq!(icon_style.props.pointer_events, PointerEventsVal::None);
        }
    }
}
